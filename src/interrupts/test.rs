use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

pub type IrqLine = usize;
pub type IsrFn = fn(*mut ());

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IrqError {
    InvalidIrq,
    SlotFull,
    NotFound,
}

#[derive(Clone, Copy)]
struct Registration {
    handler: IsrFn,
    ctx: *mut (),
}

// Safety: `ctx` is an opaque pointer owned/managed by the driver across registration/callback.
unsafe impl Send for Registration {}
unsafe impl Sync for Registration {}

const NUM_IRQS: usize = 256;

#[derive(Clone, Copy)]
struct IrqSlot {
    entry: Option<Registration>,
}

impl IrqSlot {
    const fn new() -> Self {
        Self {
            entry: None,
        }
    }
}

pub struct IrqTable {
    slots: Mutex<[IrqSlot; NUM_IRQS]>,
    next_id: AtomicU64,
}

impl IrqTable {
    pub const fn new() -> Self {
        Self {
            slots: Mutex::new([IrqSlot::new(); NUM_IRQS]),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn register(&self, irq: IrqLine, handler: IsrFn, ctx: *mut ()) -> Result<(), IrqError> {
        if irq >= NUM_IRQS {
            return Err(IrqError::InvalidIrq);
        }

        let entry = Registration { handler, ctx };

        // Disable local interrupts while holding a lock shared with IRQ context.
        without_interrupts(|| {
            let mut table = self.slots.lock();

            if let Some(_) = table[irq].entry {
                return Err(IrqError::SlotFull);
            }

            table[irq].entry = Some(entry);
            Ok(())
        })
    }

    pub fn unregister(&self, irq: IrqLine) -> Result<(), IrqError> {
        if irq >= NUM_IRQS {
            return Err(IrqError::InvalidIrq);
        }

        without_interrupts(|| {
            let mut table = self.slots.lock();
            if let Some(_) = table[irq].entry {
                table[irq].entry = None;
            }

            Err(IrqError::NotFound)
        })
    }

    // /// Called from the low-level interrupt stub for `irq`.
    // pub fn dispatch(&self, irq: IrqLine) {
    //     if irq >= NUM_IRQS {
    //         return;
    //     }
    //     // Snapshot registrations under the lock so a handler can safely
    //     // unregister itself or register another handler without deadlocking.
    //     let mut snapshot = [None; MAX_SHARED_PER_IRQ];
    //     let mut count = 0;
    //     {
    //         let table = self.slots.lock();
    //         for reg in table[irq].entries.iter().flatten() {
    //             snapshot[count] = Some(*reg);
    //             count += 1;
    //         }
    //     }
    //     for reg in snapshot[..count].iter().flatten() {
    //         (reg.handler)(reg.ctx);
    //     }
    // }
}

pub static IRQ_TABLE: IrqTable = IrqTable::new();

/// Architecture-specific helper: run `f` with local CPU interrupts disabled,
/// restoring previous interrupt state on exit.
fn without_interrupts<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    // Replace with `x86_64::instructions::interrupts::without_interrupts`
    // or your architecture's interrupt flag save/disable/restore logic.
    f()
}
