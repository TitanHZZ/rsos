// https://wiki.osdev.org/Interrupt_Descriptor_Table
// https://wiki.osdev.org/Interrupts_Tutorial
pub mod tss;
pub mod gdt;
pub mod idt;
mod apic;

// TODO: what about NMIs?: https://wiki.osdev.org/Non_Maskable_Interrupt

use crate::io_port::IoPort;
use core::arch::asm;

const PIC1: u16            = 0x20; /* IO base address for master PIC */
const PIC2: u16            = 0xA0; /* IO base address for slave PIC */
// const PIC1_COMMAND: u16 = PIC1;
const PIC1_DATA: u16       = PIC1 + 1;
// const PIC2_COMMAND: u16 = PIC2;
const PIC2_DATA: u16       = PIC2 + 1;

/// # Safety
/// 
/// The caller must ensure that both the **GDT** and **IDT** are correct, valid and loaded.
pub unsafe fn enable_interrupts() {
    unsafe {
        asm!("sti", options(nomem, nostack));
    }
}

pub fn disable_interrupts() {
    unsafe {
        asm!("cli", options(nomem, nostack));
    }
}

// https://wiki.osdev.org/8259_PIC#Disabling
/// Disables the PICs (master and slave) by masking all of their interrupts.
pub fn disable_pics() {
    IoPort::write_u8(PIC1_DATA, 0xFF);
    IoPort::write_u8(PIC2_DATA, 0xFF);
}
