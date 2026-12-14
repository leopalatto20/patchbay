import ael

# Domain-specific extensions enforcing PatchBay's two highest-risk seams at spec compile time:
# 1. Durable disk mutations (exclusive advisory lock, pre-overwrite backup, atomic write).
# 2. Cross-thread worker handoffs (explicit channel/waker transport and panic isolation).

schema DurableMutation[comp: ael.ComponentRef, slug: str](ael.Operation):
    id = "${comp.id}::${slug}" if (comp and len(slug) > 0) else ""
    component: ael.ComponentRef = comp
    subtype = "durable_mutation"
    lock_mode: "exclusive" | "shared" = "exclusive"
    backup_before_write: bool = True
    atomic_write_mechanism: str
    rollback_on_error?: str
    check:
        lock_mode == "exclusive", "Durable mutations must acquire an exclusive advisory store lock"
        backup_before_write, "Durable mutations must capture a backup before mutating existing files"
        len(atomic_write_mechanism.strip()) > 0, "Durable mutations must specify their atomic write mechanism"

schema WorkerHandoff[comp: ael.ComponentRef, slug: str](ael.Operation):
    id = "${comp.id}::${slug}" if (comp and len(slug) > 0) else ""
    component: ael.ComponentRef = comp
    subtype = "worker_handoff"
    executor: "background_os_thread" | "rune_ui_thread"
    handoff_channel: str
    panic_isolated: bool = False
    check:
        len(handoff_channel.strip()) > 0, "Cross-thread handoff operations must name their channel/waker transport"
        panic_isolated if executor == "background_os_thread", "Background OS thread operations must catch panics before replying to the UI thread"
