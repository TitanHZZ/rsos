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

use rsos::{drivers::i8042::i8042_init, interrupts::gdt::{NormalDescAccessByte, NormalDescAccessByteArgs, SegmentDescriptor, SegmentFlags}, kernel::KERNEL, log, serial_println};
use rsos::interrupts::gdt::{SystemDescAccessByteArgs, SystemDescAccessByte, SystemDescAccessByteType, GDT};
use rsos::{interrupts::{self, gdt::{Descriptor, NormalSegmentDescriptor, SystemSegmentDescriptor}}};
use rsos::interrupts::idt::{InterruptArgs, InterruptDescriptorType, IDT};
use rsos::{interrupts::tss::{TSS, TSS_SIZE, TssStackNumber}};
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
    unsafe { KERNEL.init(mb_boot_info_phy_addr) }

    // https://wiki.osdev.org/GDT_Tutorial#Flat_/_Long_Mode_Setup
    // --- setup the GDT kernel segments --- /
    let mut kcode_seg = NormalSegmentDescriptor::new();
    kcode_seg.set_flags(SegmentFlags::LONG_MODE_CODE | SegmentFlags::GRANULARITY); // 4 KB granularity (legacy compatibility)
    kcode_seg.set_access_byte(NormalDescAccessByteArgs::new(NormalDescAccessByte::EXECUTABLE | NormalDescAccessByte::PRESENT | NormalDescAccessByte::IS_CODE_OR_DATA | NormalDescAccessByte::RW));
    kcode_seg.set_limit(0xFFFFFFFF); // legacy base addr (ignored for 64 bit code execution in long mode)

    let mut kdata_seg = NormalSegmentDescriptor::new();
    kdata_seg.set_flags(SegmentFlags::GRANULARITY | SegmentFlags::DB); // TODO: DB?? what for?
    kdata_seg.set_access_byte(NormalDescAccessByteArgs::new(NormalDescAccessByte::PRESENT | NormalDescAccessByte::IS_CODE_OR_DATA | NormalDescAccessByte::RW));
    kdata_seg.set_limit(0xFFFFFFFF);

    let mut udata_seg = NormalSegmentDescriptor::new();
    udata_seg.set_flags(SegmentFlags::GRANULARITY | SegmentFlags::DB);
    udata_seg.set_access_byte(NormalDescAccessByteArgs::new(NormalDescAccessByte::PRESENT | NormalDescAccessByte::IS_CODE_OR_DATA | NormalDescAccessByte::RW | NormalDescAccessByte::DPL_LO | NormalDescAccessByte::DPL_HI));
    udata_seg.set_limit(0xFFFFFFFF);

    let mut ucode_seg = NormalSegmentDescriptor::new();
    ucode_seg.set_flags(SegmentFlags::LONG_MODE_CODE | SegmentFlags::GRANULARITY);
    ucode_seg.set_access_byte(NormalDescAccessByteArgs::new(NormalDescAccessByte::EXECUTABLE | NormalDescAccessByte::PRESENT | NormalDescAccessByte::IS_CODE_OR_DATA | NormalDescAccessByte::RW | NormalDescAccessByte::DPL_LO | NormalDescAccessByte::DPL_HI));
    ucode_seg.set_limit(0xFFFFFFFF);

    let mut tss_seg = SystemSegmentDescriptor::new();
    tss_seg.set_access_byte(SystemDescAccessByteArgs::new(SystemDescAccessByte::PRESENT, SystemDescAccessByteType::TssAvailable64bit));

    let mut tss = TSS::new();
    tss.new_stack(TssStackNumber::TssStack1, 4, true).expect("Could not create an interrupt stack");

    tss_seg.set_base(tss);
    tss_seg.set_limit(TSS_SIZE);

    let mut gdt = GDT::new();
    let kcode_seg   = gdt.new_descriptor(Descriptor::NormalDescriptor(kcode_seg)).unwrap();
    let kdata_seg   = gdt.new_descriptor(Descriptor::NormalDescriptor(kdata_seg)).unwrap();
    let udata_seg   = gdt.new_descriptor(Descriptor::NormalDescriptor(udata_seg)).unwrap();
    let ucode_seg   = gdt.new_descriptor(Descriptor::NormalDescriptor(ucode_seg)).unwrap();
    let tss_seg_sel = gdt.new_descriptor(Descriptor::SystemDescriptor(tss_seg)).unwrap();

    i8042_init().unwrap();

    interrupts::disable_pics();
    unsafe {
        gdt.load();
        TSS::load(tss_seg_sel);
        GDT::reload_seg_regs(kcode_seg);

        // set up the IDT
        IDT.register(InterruptDescriptorType::Breakpoint(breakpoint_handler), None).unwrap();
        IDT.register(InterruptDescriptorType::DoubleFault(double_fault_handler), Some(TssStackNumber::TssStack1)).unwrap();
        IDT.load();

        interrupts::enable_interrupts();
    }

    // TODO: build an interator over GTD descriptors??
    // TODO: do i need a system where i can add and remove GTD descriptors??
    // TODO: should the GDT just own the descriptors and the TSS? should the TSS be static??
    // desired interrupts usage:
    // 
    // interrupts::init();
    //
    // let tss_desc = GDT.system_descriptor().unwrap();
    // tss_desc.new_stack(TssStackNumber::TssStack1, 4, true).expect("Could not create new stack");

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
