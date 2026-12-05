use crate::interrupts::tss::TssStackNumber;
use core::{mem::size_of, arch::asm};
use crate::memory::VirtualAddress;
use bitflags::bitflags;
use spin::Mutex;

const NUM_IRQS: usize = 256;

// TODO: for external IRQs:
//       - how do i set an interrupt dispatcher (to properly send an EOI) / do i even have to do this??
//       - do i have to unmask external interrupts in the APIC?? (i think so)

#[repr(u8)]
pub enum DplLevel {
    Ring0 = 0x00 << 5, // 0b0000_0000
    Ring1 = 0x01 << 5, // 0b0010_0000
    Ring2 = 0x02 << 5, // 0b0100_0000
    Ring3 = 0x03 << 5, // 0b0110_0000
}

#[repr(u8)]
pub enum GateType {
    InterruptGate = 0x0E, // 0b0000_1110
    TrapGate      = 0x0F, // 0b0000_1111
}

const GATE_TYPE_MASK: u8 = 0b0000_1111;
const DPL_LEVEL_MASK: u8 = 0b0110_0000;

// https://en.wikipedia.org/wiki/FLAGS_register
// https://wiki.osdev.org/CPU_Registers_x86-64#RFLAGS_Register
bitflags! {
    #[repr(C)]
    #[derive(Debug)]
    struct RFLAGS: u64 {
        const CARRY_FLAG                     = 1 << 0;
        const PARITY_FLAG                    = 1 << 2;
        const AUXILIARY_CARRY_FLAG           = 1 << 4;
        const ZERO_FLAG                      = 1 << 6;
        const SIGN_FLAG                      = 1 << 7;
        const TRAP_FLAG                      = 1 << 8;
        const INTERRUPT_ENABLE_FLAG          = 1 << 9;
        const DIRECTION_FLAG                 = 1 << 10;
        const OVERFLOW_FLAG                  = 1 << 11;
        const IO_PRIVILEGE_LEVEL_LO          = 1 << 12;
        const IO_PRIVILEGE_LEVEL_HI          = 1 << 13;
        const NESTED_TASK                    = 1 << 14;
        const RESUME_FLAG                    = 1 << 16;
        const VIRTUAL_8086_MODE              = 1 << 17;
        const ALIGNMENT_CHECK_ACCESS_CONTROL = 1 << 18;
        const VIRTUAL_INTERRUPT_FLAG         = 1 << 19;
        const VIRTUAL_INTERRUPT_PENDING      = 1 << 20;
        const ID_FLAG                        = 1 << 21;
    }
}

#[repr(C, packed)]
struct IdtR {
    size: u16, // size of the IDT (minus 1)
    addr: VirtualAddress, // virtual addr of the IDT
}

#[repr(C)]
#[derive(Debug)]
pub struct InterruptArgs {
    instruction_pointer: VirtualAddress,
    code_segment: u16,
    rflags: RFLAGS,
    stack_pointer: VirtualAddress,
    stack_segment: u16,
}

// x86-interrupt calling convention
// https://github.com/rust-lang/rust/issues/40180
pub type IntFunc        = extern "x86-interrupt" fn(args: InterruptArgs);
pub type IntFuncWithErr = extern "x86-interrupt" fn(args: InterruptArgs, error_code: u64);

// this represents en entry on the IDT
// https://wiki.osdev.org/Interrupt_Descriptor_Table#Gate_Descriptor_2
#[repr(C)]
#[derive(Clone, Copy)]
struct InterruptDescriptor {
    offset_1: u16,  // offset bits 0..15
    selector: u16,  // a code segment selector in GDT or LDT
    ist: u8,        // bits 0..2 holds Interrupt Stack Table offset, rest of bits zero.
    type_attrs: u8, // gate type, dpl, and p fields
    offset_2: u16,  // offset bits 16..31
    offset_3: u32,  // offset bits 32..63
    zero: u32,      // reserved
}

impl InterruptDescriptor {
    /// Creates a new `InterruptDescriptor` with the following defaults:
    ///   - The fn offset is 0
    ///   - The code segment selector is 0x8. This is the first entry in the GDT after the null descriptor
    ///   - IST is set to 0 so, the invocation uses the current stack
    ///   - The gate type is interrupt so, interrups are disabled during handler invocation
    ///   - DPL is 0 so, only the kernel (ring 0) can invoque the fn
    ///   - PRESENT is 0
    const fn new() -> Self {
        InterruptDescriptor {
            offset_1: 0x0000,
            selector: 0x8, // just use the basic code segment in the GDT
            ist: 0x0, // by default, always use the current (kernel) stack
            type_attrs: GateType::InterruptGate as u8,
            offset_2: 0x0,
            offset_3: 0x0,
            zero: 0x0,
        }
    }

    #[allow(clippy::identity_op)]
    /// Sets the fn addr and the **present** bit.
    fn set_fn(&mut self, addr: VirtualAddress) {
        self.offset_1 = (addr >> 00) as u16 & 0xFFFF;
        self.offset_2 = (addr >> 16) as u16 & 0xFFFF;
        self.offset_3 = (addr >> 32) as u32 & 0xFFFFFFFF;

        // set the present flag
        self.type_attrs |= 0b1000_0000;
    }

    /// Sets the fn addr to 0 and unsets the **present** bit.
    fn unset_fn(&mut self) {
        self.offset_1 = 0x0;
        self.offset_2 = 0x0;
        self.offset_3 = 0x0;

        // unset the present flag
        self.type_attrs &= 0b0111_1111;
    }

    /// Sets the gate type.
    fn set_gate_type(&mut self, gate_type: GateType) {
        self.type_attrs = (self.type_attrs & !GATE_TYPE_MASK) | gate_type as u8;
    }

    /// Sets the DPL level.
    fn set_dpl_level(&mut self, dpl_level: DplLevel) {
        self.type_attrs = (self.type_attrs & !DPL_LEVEL_MASK) | dpl_level as u8;
    }

    /// Sets the IST index (the stack to use).
    fn set_ist(&mut self, ist: TssStackNumber) {
        self.ist = ist as u8 + 1;
    }
}

#[derive(Debug)]
pub enum IdtError {
    InvalidDescriptorType,
}

// TODO: document this
pub enum InterruptSlot {
    DivideError,
    DebugException,
    NonMaskableInterrupt,
    Breakpoint,
    Overflow,
    BoundRangeExceeded,
    InvalidOpcode,
    DeviceNotAvailable,
    DoubleFault,
    // CoprocessorSegmentOverrun,      // reserved
    InvalidTss,
    SegmentNotPresent,
    StackSegmentFault,
    GeneralProtection,
    PageFault,
    // IntelReserved,                  // reserved
    X87FpError,
    AlignmentCheck,
    MachineCheck,
    SimdFpException,
    VirtualizationException,
    ControlProtectionException,
    // ReservedForFutureUse(u8),       // reserved
    External(u8),
}

impl InterruptSlot {
    fn get_data(&self) -> Result<usize, IdtError> {
        match self {
            Self::DivideError                => Ok(0),
            Self::DebugException             => Ok(1),
            Self::NonMaskableInterrupt       => Ok(2),
            Self::Breakpoint                 => Ok(3),
            Self::Overflow                   => Ok(4),
            Self::BoundRangeExceeded         => Ok(5),
            Self::InvalidOpcode              => Ok(6),
            Self::DeviceNotAvailable         => Ok(7),
            Self::DoubleFault                => Ok(8),
            // Self::CoprocessorSegmentOverrun,         // reserved
            Self::InvalidTss                 => Ok(10),
            Self::SegmentNotPresent          => Ok(11),
            Self::StackSegmentFault          => Ok(12),
            Self::GeneralProtection          => Ok(13),
            Self::PageFault                  => Ok(14),
            // Self::IntelReserved,                     // reserved
            Self::X87FpError                 => Ok(16),
            Self::AlignmentCheck             => Ok(17),
            Self::MachineCheck               => Ok(18),
            Self::SimdFpException            => Ok(19),
            Self::VirtualizationException    => Ok(20),
            Self::ControlProtectionException => Ok(21),
            // Self::ReservedForFutureUse(u8),          // reserved
            Self::External(i) => {
                if *i >= 224 {
                    return Err(IdtError::InvalidDescriptorType);
                }

                Ok(*i as usize + 32)
            },
        }
    }
}

// TODO: document this
pub enum InterruptDescriptorType {
    DivideError(IntFunc),
    DebugException(IntFunc),
    NonMaskableInterrupt(IntFunc),
    Breakpoint(IntFunc),
    Overflow(IntFunc),
    BoundRangeExceeded(IntFunc),
    InvalidOpcode(IntFunc),
    DeviceNotAvailable(IntFunc),
    DoubleFault(IntFuncWithErr),
    // CoprocessorSegmentOverrun(IntFunc),      // reserved
    InvalidTss(IntFuncWithErr),
    SegmentNotPresent(IntFuncWithErr),
    StackSegmentFault(IntFuncWithErr),
    GeneralProtection(IntFuncWithErr),
    PageFault(IntFuncWithErr),
    // IntelReserved(IntFunc),                  // reserved
    X87FpError(IntFunc),
    AlignmentCheck(IntFuncWithErr),
    MachineCheck(IntFunc),
    SimdFpException(IntFunc),
    VirtualizationException(IntFunc),
    ControlProtectionException(IntFuncWithErr),
    // ReservedForFutureUse(u8, IntFunc),       // reserved
    External(u8, IntFunc),
}

impl InterruptDescriptorType {
    fn get_data(&self) -> Result<(usize, VirtualAddress), IdtError> {
        match *self {
            Self::DivideError(func)
                => Ok((0, func as VirtualAddress)),
            Self::DebugException(func)
                => Ok((1, func as VirtualAddress)),
            Self::NonMaskableInterrupt(func)
                => Ok((2, func as VirtualAddress)),
            Self::Breakpoint(func)
                => Ok((3, func as VirtualAddress)),
            Self::Overflow(func)
                => Ok((4, func as VirtualAddress)),
            Self::BoundRangeExceeded(func)
                => Ok((5, func as VirtualAddress)),
            Self::InvalidOpcode(func)
                => Ok((6, func as VirtualAddress)),
            Self::DeviceNotAvailable(func)
                => Ok((7, func as VirtualAddress)),
            Self::DoubleFault(func)
                => Ok((8, func as VirtualAddress)),
            // Self::CoprocessorSegmentOverrun(func)    // reserved
            Self::InvalidTss(func)
                => Ok((10, func as VirtualAddress)),
            Self::SegmentNotPresent(func)
                => Ok((11, func as VirtualAddress)),
            Self::StackSegmentFault(func)
                => Ok((12, func as VirtualAddress)),
            Self::GeneralProtection(func)
                => Ok((13, func as VirtualAddress)),
            Self::PageFault(func)
                => Ok((14, func as VirtualAddress)),
            // Self::IntelReserved(func)                // reserved
            Self::X87FpError(func)
                => Ok((16, func as VirtualAddress)),
            Self::AlignmentCheck(func)
                => Ok((17, func as VirtualAddress)),
            Self::MachineCheck(func)
                => Ok((18, func as VirtualAddress)),
            Self::SimdFpException(func)
                => Ok((19, func as VirtualAddress)),
            Self::VirtualizationException(func)
                => Ok((20, func as VirtualAddress)),
            Self::ControlProtectionException(func)
                => Ok((21, func as VirtualAddress)),
            // Self::ReservedForFutureUse(i, func)      // reserved
            Self::External(i, func)
                => {
                    if i >= 224 {
                        return Err(IdtError::InvalidDescriptorType);
                    }

                    Ok((i as usize + 32, func as VirtualAddress))
                },
        }
    }
}

// TODO: write docs for all of this
impl InterruptDescriptorTable {
    // TODO: disable interrupts before doing this and enable them afterwards
    // TODO: to check if interrupts are enabled: https://wiki.osdev.org/Inline_Assembly/Examples#Are_interrupts_enabled?
    pub unsafe fn register_with_options(
        &self, descriptor_type: InterruptDescriptorType, gate_type: GateType, dpl_level: DplLevel, ist: Option<TssStackNumber>,
    ) -> Result<(), IdtError> {
        let (descriptor_index, func_addr) = descriptor_type.get_data()?;

        let idt = &mut *self.0.lock();
        let idt_entry = &mut idt[descriptor_index];
        idt_entry.set_fn(func_addr);
        idt_entry.set_gate_type(gate_type);
        idt_entry.set_dpl_level(dpl_level);

        if let Some(ist) = ist {
            idt_entry.set_ist(ist);
        }

        Ok(())
    }

    pub unsafe fn register(&self, descriptor_type: InterruptDescriptorType, ist: Option<TssStackNumber>) -> Result<(), IdtError> {
        unsafe {
            self.register_with_options(descriptor_type, GateType::InterruptGate, DplLevel::Ring0, ist)
        }
    }

    pub unsafe fn unregister(&self, slot: InterruptSlot) -> Result<(), IdtError> {
        let descriptor_index = slot.get_data()?;
        let idt = &mut *self.0.lock();
        let idt_entry = &mut idt[descriptor_index];
        idt_entry.unset_fn();

        Ok(())
    }

    // TODO: double check these docs
    // /// Loads `self` as the current IDT.
    // /// 
    // /// This does not enable/disable interrupts.
    // /// 
    // /// # Safety
    // /// 
    // /// The caller must ensure that `self` is a valid IDT and interrupts **should** be
    // /// disabled before loading the IDT and enabled again afterwards.  
    pub unsafe fn load(&self) {
        let idtr = IdtR {
            size: (size_of::<[InterruptDescriptor; NUM_IRQS]>() - 1) as u16,
            addr: &*self.0.lock() as *const _ as VirtualAddress,
        };

        unsafe {
            asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags));
        }
    }
}

pub struct InterruptDescriptorTable(Mutex<[InterruptDescriptor; NUM_IRQS]>);

pub static IDT: InterruptDescriptorTable = InterruptDescriptorTable(Mutex::new([InterruptDescriptor::new(); NUM_IRQS]));
