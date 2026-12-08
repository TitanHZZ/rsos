extern crate alloc;

// https://wiki.osdev.org/Global_Descriptor_Table
// https://wiki.osdev.org/GDT_Tutorial
use crate::{log, memory::VirtualAddress};
use bitflags::bitflags;
use alloc::boxed::Box;
use core::{arch::asm};
use super::tss::TSS;

// TODO: all of these flags need proper docs

bitflags! {
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct NormalDescAccessByte: u8 {
        const ACCESSED        = 1 << 0;
        const RW              = 1 << 1; // for code segments this sets the segment as readable; for data segments, sets it as writable
        const DC              = 1 << 2; // Direction bit/Conforming bit
        const EXECUTABLE      = 1 << 3;
        const IS_CODE_OR_DATA = 1 << 4; // Descriptor type (code/data or system descriptor)
        const DPL_LO          = 1 << 5;
        const DPL_HI          = 1 << 6;
        const PRESENT         = 1 << 7;
    }
}

bitflags! {
    #[repr(C)]
    pub struct SystemDescAccessByte: u8 {
        // const TYPE         = 1 << 0 | 1 << 1 | 1 << 2 | 1 << 3;
        const IS_CODE_OR_DATA = 1 << 4; // Descriptor type (code/data or system descriptor)
        const DPL_LO          = 1 << 5;
        const DPL_HI          = 1 << 6;
        const PRESENT         = 1 << 7;
    }
}

bitflags! {
    #[repr(C)]
    pub struct SegmentFlags: u8 {
        // const RESERVED    = 1 << 0;
        const LONG_MODE_CODE = 1 << 1;
        const DB             = 1 << 2;
        const GRANULARITY    = 1 << 3;
    }
}

#[repr(u8)]
pub enum SystemDescAccessByteType {
    LDT               = 0x2,
    TssAvailable64bit = 0x9,
    TssBusy64bit      = 0xb,
}

#[repr(C)]
pub struct NormalSegmentDescriptor {
    limit_0: u16,
    base_0: u16,
    base_1: u8,
    access_byte: u8, // NormalAccessByte or SystemSegmentAccessByte
    limit_1_and_flags: u8,
    base_2: u8,
}

#[repr(C)]
pub struct SystemSegmentDescriptor {
    normal_desc: NormalSegmentDescriptor,
    base_3: u32,
    reserved: u32,
}

impl NormalSegmentDescriptor {
    /// Creates a completly zeroed out `NormalSegmentDescriptor`.
    pub fn new() -> Self {
        NormalSegmentDescriptor {
            limit_0: 0,
            base_0: 0,
            base_1: 0,
            access_byte: 0,
            limit_1_and_flags: 0,
            base_2: 0,
        }
    }

    fn as_u64(&self) -> u64 {
          (self.limit_0 as u64)           << 00
        | (self.base_0 as u64)            << 16
        | (self.base_1 as u64)            << 32
        | (self.access_byte as u64)       << 40
        | (self.limit_1_and_flags as u64) << 48
        | (self.base_2 as u64)            << 56
    }
}

impl SystemSegmentDescriptor {
    /// Creates a completly zeroed out `SystemSegmentDescriptor`.
    pub fn new() -> Self {
        SystemSegmentDescriptor {
            normal_desc: NormalSegmentDescriptor::new(),
            base_3: 0,
            reserved: 0,
        }
    }

    fn as_lo_hi(&self) -> (u64, u64) {
        (self.normal_desc.as_u64(), self.base_3 as u64 | ((self.reserved as u64) << 32))
    }
}

pub struct NormalDescAccessByteArgs {
    flags: NormalDescAccessByte,
}

impl NormalDescAccessByteArgs {
    pub fn new(flags: NormalDescAccessByte) -> Self {
        NormalDescAccessByteArgs { flags }
    }
}

pub struct SystemDescAccessByteArgs {
    flags: SystemDescAccessByte,
    seg_type: SystemDescAccessByteType,
}

impl SystemDescAccessByteArgs {
    pub fn new(flags: SystemDescAccessByte, seg_type: SystemDescAccessByteType) -> Self {
        SystemDescAccessByteArgs { flags, seg_type }
    }
}

pub trait SegmentDescriptor {
    type SegmentDescriptorArgs;
    type BaseTyp;

    fn set_limit(&mut self, limit: u32);
    fn set_base(&mut self, base: Self::BaseTyp);
    fn set_access_byte(&mut self, args: Self::SegmentDescriptorArgs);
    fn set_flags(&mut self, flags: SegmentFlags);
}

impl SegmentDescriptor for NormalSegmentDescriptor {
    type SegmentDescriptorArgs = NormalDescAccessByteArgs;
    type BaseTyp = VirtualAddress;

    fn set_limit(&mut self, limit: u32) {
        self.limit_0 = (limit & 0xFFFF) as u16;
        self.limit_1_and_flags = (self.limit_1_and_flags & 0xF0) | ((limit >> 16) & 0x0F) as u8;
    }

    #[allow(clippy::identity_op)]
    fn set_base(&mut self, base: Self::BaseTyp) {
        self.base_0 = ((base >> 00) & 0x0000_FFFF) as u16;
        self.base_1 = ((base >> 16) & 0x0000_00FF) as u8;
        self.base_2 = ((base >> 24) & 0x0000_00FF) as u8;
    }

    fn set_access_byte(&mut self, args: Self::SegmentDescriptorArgs) {
        self.access_byte = args.flags.bits();
    }

    fn set_flags(&mut self, flags: SegmentFlags) {
        self.limit_1_and_flags = (self.limit_1_and_flags & 0x0F) | (flags.bits() << 4);
    }
}

impl SegmentDescriptor for SystemSegmentDescriptor {
    type SegmentDescriptorArgs = SystemDescAccessByteArgs;
    type BaseTyp = Box<TSS>;

    fn set_limit(&mut self, limit: u32) {
        self.normal_desc.set_limit(limit);
    }

    fn set_base(&mut self, base: Self::BaseTyp) {
        // TODO: is leaking fine since we still have the addr and the descriptor now owns the data??
        let base = Box::leak(base) as *const TSS as VirtualAddress;
        self.normal_desc.set_base(base);
        self.base_3 = ((base >> 32) & 0xFFFF_FFFF) as u32;
    }

    fn set_access_byte(&mut self, args: Self::SegmentDescriptorArgs) {
        self.normal_desc.access_byte = args.flags.bits();
        self.normal_desc.access_byte |= args.seg_type as u8;
    }

    fn set_flags(&mut self, flags: SegmentFlags) {
        self.normal_desc.set_flags(flags);
    }
}

pub enum Descriptor {
    NormalDescriptor(NormalSegmentDescriptor),
    SystemDescriptor(SystemSegmentDescriptor),
}

#[repr(C)]
/// This represents a 64bit long-mode GDT that holds at most 5 normal descriptors (including the null descriptor) and 1 system segment.
pub struct GDT {
    descriptors: [u64; 7],

    // metadata to keep track of the GDT state
    normal_desc_count: u8,
    system_desc_count: u8,
}

// https://wiki.osdev.org/Segment_Selector
// TODO: it might make sense to add support for TI's and RPL's != 0
#[repr(C)]
pub struct SegmentSelector {
    selector: u16,
}

impl SegmentSelector {
    pub fn as_u16(&self) -> u16 {
        self.selector
    }
}

#[repr(C, packed)]
#[allow(clippy::upper_case_acronyms)]
struct GDTR {
    size: u16,
    offset: u64,
}

#[derive(Debug)]
pub enum GdtError {
    NotEnoughGdtSpace,
}

impl GDT {
    /// Creates a new GDT with just a null descriptor,
    pub fn new() -> Box<Self> {
        Box::new(GDT {
            descriptors: [0; 7],
            normal_desc_count: 1,
            system_desc_count: 0,
        })
    }

    // TODO: should this just be done in *new()*?? it would also mean that i would not need the descriptor counters
    // https://wiki.osdev.org/GDT_Tutorial#Flat_/_Long_Mode_Setup
    pub unsafe fn init(&mut self) {
        let base_normal_desc_access_byte_flags =
            NormalDescAccessByte::PRESENT | NormalDescAccessByte::IS_CODE_OR_DATA | NormalDescAccessByte::RW;

        let mut kcode_seg = NormalSegmentDescriptor::new();
        kcode_seg.set_flags(SegmentFlags::LONG_MODE_CODE | SegmentFlags::GRANULARITY); // 4 KB granularity (legacy compatibility)
        kcode_seg.set_access_byte(NormalDescAccessByteArgs::new(base_normal_desc_access_byte_flags | NormalDescAccessByte::EXECUTABLE));
        kcode_seg.set_limit(0xFFFF_FFFF); // legacy base addr (ignored for 64 bit code execution in long mode)

        let mut kdata_seg = NormalSegmentDescriptor::new();
        kdata_seg.set_flags(SegmentFlags::GRANULARITY | SegmentFlags::DB); // TODO: DB?? what for?
        kdata_seg.set_access_byte(NormalDescAccessByteArgs::new(base_normal_desc_access_byte_flags));
        kdata_seg.set_limit(0xFFFF_FFFF);

        let mut udata_seg = NormalSegmentDescriptor::new();
        udata_seg.set_flags(SegmentFlags::GRANULARITY | SegmentFlags::DB);
        udata_seg.set_access_byte(NormalDescAccessByteArgs::new(base_normal_desc_access_byte_flags | NormalDescAccessByte::DPL_LO | NormalDescAccessByte::DPL_HI));
        udata_seg.set_limit(0xFFFF_FFFF);

        let mut ucode_seg = NormalSegmentDescriptor::new();
        ucode_seg.set_flags(SegmentFlags::LONG_MODE_CODE | SegmentFlags::GRANULARITY);
        ucode_seg.set_access_byte(NormalDescAccessByteArgs::new(base_normal_desc_access_byte_flags | NormalDescAccessByte::EXECUTABLE | NormalDescAccessByte::DPL_LO | NormalDescAccessByte::DPL_HI));
        ucode_seg.set_limit(0xFFFF_FFFF);
    }

    /// Adds `desc` to the GDT and returs a SegmentSelector that points to the newly added descriptor.
    pub fn new_descriptor(&mut self, desc: Descriptor) -> Result<SegmentSelector, GdtError> {
        match desc {
            Descriptor::NormalDescriptor(n_desc) => {
                // make sure that the max limit is not violated
                if self.normal_desc_count >= 5 {
                    return Err(GdtError::NotEnoughGdtSpace);
                }

                let gdt_entry = n_desc.as_u64();
                let gdt_offset: usize = self.normal_desc_count as usize + self.system_desc_count as usize * 2;
                debug_assert!(gdt_offset <= 6);

                self.normal_desc_count += 1;
                self.descriptors[gdt_offset] = gdt_entry;
                log!(ok, "normal descriptor: 0x{:016X}", gdt_entry);
                Ok(SegmentSelector {
                    selector: (gdt_offset * 8) as u16,
                })
            },
            Descriptor::SystemDescriptor(s_desc) => {
                // make sure that the max limit id not violated
                if self.system_desc_count >= 1 {
                    return Err(GdtError::NotEnoughGdtSpace);
                }

                let (gdt_entry_lo, gdt_entry_hi) = s_desc.as_lo_hi();
                let gdt_offset: usize = self.normal_desc_count as usize + self.system_desc_count as usize * 2;
                debug_assert!(gdt_offset <= 5);

                self.system_desc_count += 1;
                self.descriptors[gdt_offset] = gdt_entry_lo;
                self.descriptors[gdt_offset + 1] = gdt_entry_hi;
                log!(ok, "system descriptor: {:8X} {:8X}", gdt_entry_lo, gdt_entry_hi);
                Ok(SegmentSelector {
                    selector: (gdt_offset * 8) as u16,
                })
            }
        }
    }

    // TODO: does this need to check if any descriptors were added??
    /// Loads the current GDT.
    /// 
    /// This does not reload segment registers altough it is necessary to do so with `reload_seg_regs()`.
    /// 
    /// # Safety
    /// 
    /// The caller must ensure that `self` is valid.
    pub unsafe fn load(self: Box<Self>) {
        let gdtr = GDTR {
            size: ((self.normal_desc_count + self.system_desc_count * 2) * 8 - 1) as u16,
            offset: Box::leak(self) as *const GDT as u64,
        };

        unsafe {
            asm!("lgdt [{}]", in(reg) &gdtr, options(nostack, preserves_flags));
        }
    }

    // TODO: do i have to call this from outside of this module??
    // TODO: this needs to be fixed to take into consideration all the new descriptors
    // TODO: should this be done right in *load()*? although i think the tss must be loaded first
    /// Reloads all segment registers: cs, ss, ds, es, fs and gs.
    /// 
    /// The cs register will have the value of `code_sel` and the rest of the registers will be set to 0.
    /// 
    /// # Safety
    /// 
    /// The caller must ensure that `code_sel` is a valid segment selector and that the GDT is valid and correctly loaded.
    // https://wiki.osdev.org/GDT_Tutorial#Long_Mode_2
    pub unsafe fn reload_seg_regs(code_sel: SegmentSelector) {
        unsafe {
            asm!(
                "push {sel}",             // Push code segment to stack, 0x08 is a stand-in for your code segment
                "lea {tmp}, [13f + rip]", // Load address of the label `13` into `reg`
                "push {tmp}",             // Push this value to the stack
                "retfq",                  // Perform a far return
                "13:",
                // Reload data segment registers
                "mov rax, 0", // 0x10 is a stand-in for your data segment
                "mov ss, rax",
                "mov ds, rax",
                "mov es, rax",
                "mov fs, rax",
                "mov gs, rax",
                sel = in(reg) code_sel.as_u16() as u64,
                tmp = lateout(reg) _,
            );
        }
    }
}
