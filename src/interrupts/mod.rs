// https://wiki.osdev.org/Interrupt_Descriptor_Table
// https://wiki.osdev.org/Interrupts_Tutorial
pub mod tss;
pub mod gdt;
pub mod idt;
mod apic;

use crate::{interrupts::{gdt::GDT, tss::TSS}, io_port::IoPort};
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

// https://wiki.osdev.org/8259_PIC#Disabling
/// Disables the PICs (master and slave) by masking all of their interrupts.
fn disable_pics() {
    IoPort::write_u8(PIC1_DATA, 0xFF);
    IoPort::write_u8(PIC2_DATA, 0xFF);
}

// TODO: document the interrupts initialization process
pub unsafe fn init_for_core() {
    // disable the legacy PICs
    disable_pics();

    // create the TSS for the running core
    // TODO: i have to save a reference to the TSS somewhere
    let tss = TSS::new();

    // create and initialize the GDT for the running core
    // TODO: what about the unwrap??
    // TODO: what do i do with the userspace segment selectors?? should be stored somewhere to be used when going to userspace
    let mut gdt = GDT::new();
    let (kcode_sel, kdata_sel, udata_sel, ucode_sel, tss_sel) = unsafe { gdt.init(&tss).unwrap() };

    // load the GDT and the TSS in the correct order
    unsafe {
        gdt.load();
        TSS::load(tss_sel);
        GDT::reload_selectors(kcode_sel, kdata_sel);
    }

    // setup the IDT
    // TODO: setup the spurious interrupt entry in the IDT

    unsafe { enable_interrupts() }
}
