extern crate alloc;

// https://wiki.osdev.org/Global_Descriptor_Table
// https://wiki.osdev.org/GDT_Tutorial
use crate::{assert_called_once, interrupts::tss::TSS, log, memory::VirtualAddress};
use bitflags::bitflags;
use alloc::boxed::Box;
use core::{arch::asm};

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
        const GRANULARITY    = 1 << 3; // 4 KB granularity (legacy compatibility)
    }
}

#[repr(u8)]
pub enum SystemDescAccessByteType {
    LDT               = 0x2,
    TssAvailable64bit = 0x9,
    TssBusy64bit      = 0xb,
}

#[repr(C)]
pub struct NormalSegDesc {
    limit_0: u16,
    base_0: u16,
    base_1: u8,
    access_byte: u8, // NormalAccessByte or SystemSegmentAccessByte
    limit_1_and_flags: u8,
    base_2: u8,
}

#[repr(C)]
pub struct SystemSegDesc {
    normal_desc: NormalSegDesc,
    base_3: u32,
    reserved: u32,
}

impl NormalSegDesc {
    /// Creates a completly zeroed out `NormalSegmentDescriptor`.
    pub fn new() -> Self {
        NormalSegDesc {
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

impl SystemSegDesc {
    /// Creates a completly zeroed out `SystemSegmentDescriptor`.
    pub fn new() -> Self {
        SystemSegDesc {
            normal_desc: NormalSegDesc::new(),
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

    // legacy base addr (ignored for 64 bit code execution in long mode)
    fn set_limit(&mut self, limit: u32);

    fn set_base(&mut self, base: VirtualAddress);
    fn set_access_byte(&mut self, args: Self::SegmentDescriptorArgs);
    fn set_flags(&mut self, flags: SegmentFlags);
}

impl SegmentDescriptor for NormalSegDesc {
    type SegmentDescriptorArgs = NormalDescAccessByteArgs;

    fn set_limit(&mut self, limit: u32) {
        self.limit_0 = (limit & 0xFFFF) as u16;
        self.limit_1_and_flags = (self.limit_1_and_flags & 0xF0) | ((limit >> 16) & 0x0F) as u8;
    }

    #[allow(clippy::identity_op)]
    fn set_base(&mut self, base: VirtualAddress) {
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

impl SegmentDescriptor for SystemSegDesc {
    type SegmentDescriptorArgs = SystemDescAccessByteArgs;

    fn set_limit(&mut self, limit: u32) {
        self.normal_desc.set_limit(limit);
    }

    fn set_base(&mut self, base: VirtualAddress) {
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
    NormalDescriptor(NormalSegDesc),
    SystemDescriptor(SystemSegDesc),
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
//       - i need this to enter userspace
//       - CPU should throw a general fault protection with RPL privilege bits to 0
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
    /// Creates a new GDT with just a null descriptor.
   pub(super) fn new() -> Box<Self> {
        Box::new(GDT {
            descriptors: [0; 7],
            normal_desc_count: 1,
            system_desc_count: 0,
        })
    }

    // https://wiki.osdev.org/GDT_Tutorial#Flat_/_Long_Mode_Setup
    pub(super) unsafe fn init(self: &mut Box<GDT>, tss: &TSS)
    -> Result<(SegmentSelector, SegmentSelector, SegmentSelector, SegmentSelector, SegmentSelector), GdtError> {
        assert_called_once!("Cannot call GDT::init() more than once");
        let base_access_byte_flags =
            NormalDescAccessByte::PRESENT | NormalDescAccessByte::IS_CODE_OR_DATA | NormalDescAccessByte::RW;

        let mut kcode_seg = NormalSegDesc::new();
        kcode_seg.set_flags(SegmentFlags::LONG_MODE_CODE | SegmentFlags::GRANULARITY);
        kcode_seg.set_access_byte(NormalDescAccessByteArgs::new(base_access_byte_flags | NormalDescAccessByte::EXECUTABLE));
        kcode_seg.set_limit(0xFFFF_FFFF);

        let mut kdata_seg = NormalSegDesc::new();
        kdata_seg.set_flags(SegmentFlags::GRANULARITY | SegmentFlags::DB); // TODO: DB?? what for?
        kdata_seg.set_access_byte(NormalDescAccessByteArgs::new(base_access_byte_flags));
        kdata_seg.set_limit(0xFFFF_FFFF);

        let mut udata_seg = NormalSegDesc::new();
        udata_seg.set_flags(SegmentFlags::GRANULARITY | SegmentFlags::DB);
        udata_seg.set_limit(0xFFFF_FFFF);
        udata_seg.set_access_byte(NormalDescAccessByteArgs::new(
            base_access_byte_flags | NormalDescAccessByte::DPL_LO | NormalDescAccessByte::DPL_HI));

        let mut ucode_seg = NormalSegDesc::new();
        ucode_seg.set_flags(SegmentFlags::LONG_MODE_CODE | SegmentFlags::GRANULARITY);
        ucode_seg.set_limit(0xFFFF_FFFF);
        ucode_seg.set_access_byte(NormalDescAccessByteArgs::new(
            base_access_byte_flags | NormalDescAccessByte::EXECUTABLE | NormalDescAccessByte::DPL_LO | NormalDescAccessByte::DPL_HI));

        let mut tss_seg = SystemSegDesc::new();
        tss_seg.set_base(tss as *const TSS as VirtualAddress);
        tss_seg.set_limit(tss.size() - 1);
        tss_seg.set_access_byte(SystemDescAccessByteArgs::new(
            SystemDescAccessByte::PRESENT, SystemDescAccessByteType::TssAvailable64bit));

        // kernel space segments (ring 0)
        let kcode_sel = self.new_descriptor(Descriptor::NormalDescriptor(kcode_seg))?;
        let kdata_sel = self.new_descriptor(Descriptor::NormalDescriptor(kdata_seg))?;

        // user space segments (ring 3)
        let udata_sel = self.new_descriptor(Descriptor::NormalDescriptor(udata_seg))?;
        let ucode_sel = self.new_descriptor(Descriptor::NormalDescriptor(ucode_seg))?;

        // TSS segment (for interrupts)
        let tss_sel   = self.new_descriptor(Descriptor::SystemDescriptor(tss_seg))?;

        Ok((kcode_sel, kdata_sel, udata_sel, ucode_sel, tss_sel))
    }

    /// Adds `desc` to the GDT and returs a SegmentSelector that points to the newly added descriptor.
    fn new_descriptor(&mut self, desc: Descriptor) -> Result<SegmentSelector, GdtError> {
        match desc {
            Descriptor::NormalDescriptor(n_desc) => {
                // make sure that the max limit is not violated
                if self.normal_desc_count >= 5 {
                    return Err(GdtError::NotEnoughGdtSpace);
                }

                let gdt_entry = n_desc.as_u64();
                let gdt_offset: usize = self.normal_desc_count as usize + self.system_desc_count as usize * 2;
                assert!(gdt_offset <= 6);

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
                assert!(gdt_offset <= 5);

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

    // TODO: make this check if init() has been called
    /// Loads the current GDT.
    /// 
    /// This does not reload segment registers altough it is necessary to do so with `reload_selectors()`.
    /// 
    /// # Safety
    /// 
    /// The caller must ensure that `self` is valid.
    pub(super) unsafe fn load(self: Box<Self>) {
        let gdtr = GDTR {
            size: ((self.normal_desc_count + self.system_desc_count * 2) * 8 - 1) as u16,
            offset: Box::leak(self) as *const GDT as u64,
        };

        unsafe {
            asm!("lgdt [{}]", in(reg) &gdtr, options(nostack, preserves_flags));
        }
    }

    /// Reloads all segment registers: cs, ss, ds, es, fs and gs.
    /// 
    /// The cs register will have the value of `kcode_sel` and the rest of the registers will be set to `kdata_sel`.
    /// 
    /// # Safety
    /// 
    /// The caller must ensure that `kcode_sel` and `kdata_sel` are valid segment selectors and that the GDT is valid and correctly loaded.
    // https://wiki.osdev.org/GDT_Tutorial#Long_Mode_2
    pub(super) unsafe fn reload_selectors(kcode_sel: SegmentSelector, kdata_sel: SegmentSelector) {
        unsafe {
            asm!(
                "push {cs}",               // push code segment to stack
                "lea  {tmp}, [13f + rip]", // load address of the label `13` into `reg`
                "push {tmp}",              // push this value to the stack
                "retfq",                   // perform a far return
                "13:",

                // reload data segment registers
                "mov ss, {ds:x}",
                "mov ds, {ds:x}",
                "mov es, {ds:x}",
                "mov fs, {ds:x}",
                "mov gs, {ds:x}",
                cs  = in(reg) kcode_sel.as_u16() as u64,
                ds  = in(reg) kdata_sel.as_u16() as u64,
                tmp = lateout(reg) _,
            );
        }
    }
}
