//! Background worker: owns every filesystem operation (discovery, store mutations, planning,
//! sync, rollback) and sends immutable [`AppSnapshot`]s back to the UI thread.
//!
//! - [`mod`] (this file): protocol types (`Activity`, `Command`, `Notice`, `WorkerEvent`) and the
//!   UI-side `Worker` handle (`rune::task::serve`).
//! - [`engine`]: worker-thread `Engine` executing `patchbay-core` and `patchbay-adapters` calls
//!   with zero Rune imports.

mod engine;

use std::ops::ControlFlow;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

use patchbay_core::{AgentId, PathContext, Slug};
use rune::Waker;

use crate::snapshot::AppSnapshot;
use crate::worker::engine::Engine;

/// What the worker is currently doing (shown in the status chrome).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Activity {
    #[default]
    Idle,
    Scanning,
    Updating,
    Importing,
    Applying,
    RollingBack,
}

impl Activity {
    pub fn label(self) -> &'static str {
        match self {
            Activity::Idle => "Idle",
            Activity::Scanning => "Scanning…",
            Activity::Updating => "Updating…",
            Activity::Importing => "Importing…",
            Activity::Applying => "Applying…",
            Activity::RollingBack => "Rolling back…",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Rescan,
    SetSkillEnabled {
        slug: Slug,
        agent: AgentId,
        enabled: bool,
    },
    SetPromptEnabled {
        slug: Slug,
        agent: AgentId,
        enabled: bool,
    },
    /// Creates or updates a canonical prompt module (`prompts/<slug>.md`).
    SavePrompt {
        slug: Slug,
        markdown: String,
    },
    /// Deletes a canonical prompt module after backing it up.
    DeletePrompt {
        slug: Slug,
    },
    /// Reorders canonical prompt modules according to `ordered` (`10, 20, 30, ...`).
    ReorderPrompts {
        ordered: Vec<Slug>,
    },
    /// Imports one unmanaged skill group using the default enablement rules.
    ImportSkill {
        slug: Slug,
    },
    /// Imports one specific copy of a diverged skill.
    ImportCandidate {
        slug: Slug,
        entry_path: PathBuf,
    },
    /// Imports every unmanaged skill that needs no user choice.
    ImportAllSafe,
    /// Approves replacing one unmanaged target path in the next plan (shown as a conflict).
    ApproveUnmanaged {
        path: PathBuf,
    },
    /// Applies the sync plan previously previewed as `expected_plan_id`.
    ApplySync {
        expected_plan_id: u64,
    },
    RollbackLast,
    /// Rolls back a specific retained sync backup snapshot by ID.
    RollbackSnapshot {
        snapshot_id: String,
    },
}

impl Command {
    pub fn activity(&self) -> Activity {
        match self {
            Command::Rescan => Activity::Scanning,
            Command::SetSkillEnabled { .. }
            | Command::SetPromptEnabled { .. }
            | Command::SavePrompt { .. }
            | Command::DeletePrompt { .. }
            | Command::ReorderPrompts { .. }
            | Command::ApproveUnmanaged { .. } => Activity::Updating,
            Command::ImportSkill { .. }
            | Command::ImportCandidate { .. }
            | Command::ImportAllSafe => Activity::Importing,
            Command::ApplySync { .. } => Activity::Applying,
            Command::RollbackLast | Command::RollbackSnapshot { .. } => Activity::RollingBack,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Info(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Started {
        activity: Activity,
    },
    Finished {
        seq: u64,
        snapshot: Arc<AppSnapshot>,
        notice: Option<Notice>,
    },
}

struct Envelope {
    seq: u64,
    command: Command,
}

type WakerSlot = Arc<Mutex<Option<Waker>>>;

/// UI-side handle to the worker thread.
pub struct Worker {
    commands: Sender<Envelope>,
    events: Receiver<WorkerEvent>,
    waker: WakerSlot,
    next_seq: u64,
}

impl Worker {
    /// Starts the worker thread for `ctx`. No I/O happens until a command arrives.
    pub fn spawn(ctx: PathContext) -> std::io::Result<Self> {
        let (commands, command_rx) = mpsc::channel::<Envelope>();
        let (event_tx, events) = mpsc::channel::<WorkerEvent>();
        let waker: WakerSlot = Arc::new(Mutex::new(None));

        let mut engine = Engine::new(ctx);
        let wake_slot = waker.clone();
        let emit = move |event: WorkerEvent| -> bool {
            let sent = event_tx.send(event).is_ok();
            let wake = wake_slot.lock().ok().and_then(|w| w.clone());
            if let Some(wake) = wake {
                wake();
            }
            sent
        };

        rune::task::serve("patchbay-worker", command_rx, move |env: Envelope| {
            let started = emit(WorkerEvent::Started {
                activity: env.command.activity(),
            });
            if !started {
                return ControlFlow::Break(());
            }
            let (notice, snapshot) = match panic::catch_unwind(AssertUnwindSafe(|| {
                let notice = engine.run(env.command);
                (notice, engine.snapshot())
            })) {
                Ok(outcome) => outcome,
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("unexpected panic");
                    (
                        Some(Notice::Error(format!("Worker error: {msg}"))),
                        engine.snapshot(),
                    )
                }
            };
            if emit(WorkerEvent::Finished {
                seq: env.seq,
                snapshot,
                notice,
            }) {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })?;

        Ok(Self {
            commands,
            events,
            waker,
            next_seq: 1,
        })
    }

    /// Installs the Rune waker so finished work schedules a frame.
    pub fn set_waker(&self, waker: Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Queues `command` and returns its sequence number (or `None` if the worker stopped).
    pub fn send(&mut self, command: Command) -> Option<u64> {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.commands
            .send(Envelope { seq, command })
            .ok()
            .map(|_| seq)
    }

    pub fn try_recv(&self) -> Result<WorkerEvent, TryRecvError> {
        self.events.try_recv()
    }

    #[cfg(test)]
    pub fn disconnected_for_test() -> Self {
        let (commands, _command_rx) = mpsc::channel();
        let (_event_tx, events) = mpsc::channel();
        Self {
            commands,
            events,
            waker: Arc::new(Mutex::new(None)),
            next_seq: 1,
        }
    }

    #[cfg(test)]
    pub fn recv_timeout(&self, timeout: std::time::Duration) -> Option<WorkerEvent> {
        self.events.recv_timeout(timeout).ok()
    }
}
