#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]
#![feature(custom_test_frameworks)]
#![test_runner(rsos::test_runner)]
#![reexport_test_harness_main = "test_main"]

// https://www.reddit.com/r/rust/comments/req4w2/everything_you_never_wanted_to_know_about_linker/
// https://wiki.osdev.org/Higher_Half_x86_Bare_Bones
// https://mcyoung.xyz/2021/06/01/linker-script/
// https://wiki.osdev.org/Higher_Half_Kernel
// https://medium.com/@connorstack/how-does-a-higher-half-kernel-work-107194e46a64
// https://simonis.github.io/Memory/

// TODO: look into stack probes

extern crate alloc;

use rsos::{assert_called_once, drivers::i8042::i8042_init, interrupts::gdt::{NormalDescAccessByte, NormalDescAccessByteArgs, SegmentDescriptor, SegmentFlags}};
use rsos::{interrupts::{self, gdt::{Descriptor, NormalSegDesc, SystemSegDesc}}, kernel::KERNEL, serial_println};
use rsos::interrupts::gdt::{SystemDescAccessByteArgs, SystemDescAccessByte, SystemDescAccessByteType, GDT};
use rsos::interrupts::idt::{InterruptArgs, InterruptDescriptorType, IDT};
use rsos::{interrupts::tss::{TSS, TssStackNumber}};
use core::{arch::asm, panic::PanicInfo};

#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // log!(failed, "Kernel Panic occurred!");
    serial_println!("{}", info);
    rsos::hlt();
}

#[cfg(test)]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    rsos::test_panic_handler(info);
}

// fn print_mem_status(mb_info: &MbBootInfo) {
//     let mem_map = mb_info.get_tag::<MemoryMap>().expect("Mem map tag is not present.");
//     let mem_map_entries = mem_map.entries().expect("Only 64bit mem map entries are supported.");
//     serial_println!("Memory areas:");
//     for entry in mem_map_entries {
//         serial_println!(
//             "\tstart: 0x{:x}, length: {:.2} MB, type: {:?}",
//             entry.base_addr,
//             entry.length as f64 / 1024.0 / 1024.0,
//             entry.entry_type()
//         );
//     }
//     let total_memory: u64 = mem_map_entries.usable_areas()
//         .map(|entry| entry.length)
//         .sum();
//     serial_println!(
//         "Total (available) memory: {} bytes ({:.2} GB)",
//         total_memory,
//         total_memory as f64 / 1024.0 / 1024.0 / 1024.0
//     );
// }

/// This is the Rust entry point into the OS.
/// 
/// # Safety
/// 
/// The caller must ensure that the function never gets called more than once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn main(mb_boot_info_phy_addr: *const u8) -> ! {
    assert_called_once!("Cannot call rsos::main() more than once");
    unsafe { KERNEL.init(mb_boot_info_phy_addr) }

    unsafe {
        interrupts::init_for_core();

        // setup an interrupt stack
        // tss.new_stack(TssStackNumber::TssStack1, 4, true).expect("Could not create an interrupt stack");

        // TODO: make this work AFTER initializing interrupts
        // set up the IDT
        // IDT.register(InterruptDescriptorType::Breakpoint(breakpoint_handler), None).unwrap();
        // IDT.register(InterruptDescriptorType::DoubleFault(double_fault_handler), Some(TssStackNumber::TssStack1)).unwrap();
        // IDT.load();
    }

    i8042_init().unwrap();

    // trigger a breakpoint interrupt
    unsafe {
        asm!("int3");
    }

    // // to be used later
    // assert!(mb_info.get_tag::<AcpiNewRsdp>().is_some());

    #[cfg(test)]
    test_main();

    serial_println!("Hello, World!");
    rsos::hlt();
}

extern "x86-interrupt" fn breakpoint_handler(args: InterruptArgs) {
    serial_println!("Got breakpoint exception!");
    serial_println!("{:#?}", args);
}

extern "x86-interrupt" fn double_fault_handler(args: InterruptArgs, error_code: u64) {
    serial_println!("Got Double Fault exception!");
    serial_println!("{:#?}", args);
    serial_println!("error code: {}", error_code);
    rsos::hlt();
}
