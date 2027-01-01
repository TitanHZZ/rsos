// https://wiki.osdev.org/Interrupt_Descriptor_Table
// https://wiki.osdev.org/Interrupts_Tutorial
pub mod tss;
pub mod gdt;
pub mod idt;
mod apic;

use crate::{interrupts::{gdt::GDT, idt::IDT, tss::TSS}, io_port::IoPort};
use core::arch::asm;

// TODO: what about NMIs?: https://wiki.osdev.org/Non_Maskable_Interrupt

const PIC1: u16            = 0x20; /* IO base address for master PIC */
const PIC2: u16            = 0xA0; /* IO base address for slave PIC */
// const PIC1_COMMAND: u16 = PIC1;
const PIC1_DATA: u16       = PIC1 + 1;
// const PIC2_COMMAND: u16 = PIC2;
const PIC2_DATA: u16       = PIC2 + 1;

/// # Safety
/// 
/// The caller must ensure that both the **GDT** and **IDT** are correct, valid and loaded.
unsafe fn enable_interrupts() {
    unsafe {
        asm!("sti", options(nomem, nostack));
    }
}

fn disable_interrupts() {
    unsafe {
        asm!("cli", options(nomem, nostack));
    }
}

// https://wiki.osdev.org/Inline_Assembly/Examples#Are_interrupts_enabled?
fn are_interrupts_enabled() -> bool {
    let flags: u64;
    unsafe {
        asm!(
            "pushfq",
            "pop {}",
            out(reg) flags,
            options(nomem, preserves_flags),
        );
    }

    (flags & (1 << 9)) != 0
}

// TODO: should this be unsafe ??
// TODO: could i get problems with time of read and time of write race conditions?? use a lock??
//       - should it also happen when using the enable/disable interrupts functions??
fn with_interrupts_disabled<O>(f: O, preserve_initial_state: bool) where O: FnOnce() {
    // disable interrupts
    let reenable_interrupts = are_interrupts_enabled();
    disable_interrupts();

    f();

    if reenable_interrupts || !preserve_initial_state {
        unsafe { enable_interrupts() }
    }
}

// https://wiki.osdev.org/8259_PIC#Disabling
/// Disables the PICs (master and slave) by masking all of their interrupts.
fn disable_pics() {
    IoPort::write_u8(PIC1_DATA, 0xFF);
    IoPort::write_u8(PIC2_DATA, 0xFF);
}

// TODO: for external IRQs:
//       - how do i set an interrupt dispatcher (to properly send an EOI) / do i even have to do this??
//       - do i have to unmask external interrupts in the APIC?? (i think so)

// TODO: setup the spurious interrupt entry in the IDT
// TODO: document the interrupts initialization process
pub unsafe fn init_for_core() {
    // disable the legacy PICs
    disable_pics();

    // create the TSS for the running core
    // TODO: i have to save a reference to the TSS somewhere
    // TODO: how can i have the main kernel structure point at different things when running code on different cores??
    let tss = TSS::new();

    // create and initialize the GDT for the running core
    // TODO: what about the unwrap??
    // TODO: what do i do with the userspace segment selectors?? should be stored somewhere to be used when going to userspace
    let mut gdt = GDT::new();
    let (kcode_sel, kdata_sel, udata_sel, ucode_sel, tss_sel) = unsafe { gdt.init(&tss).unwrap() };

    // load the GDT, the TSS and the IDT in the correct order
    unsafe {
        gdt.load();
        TSS::load(tss_sel);
        GDT::reload_selectors(kcode_sel, kdata_sel);
        IDT.load();
    }

    unsafe { enable_interrupts() }
}
