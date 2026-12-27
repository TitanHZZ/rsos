use crate::interrupts::{tss::TssStackNumber, with_interrupts_disabled};
use core::{mem::size_of, arch::asm};
use crate::memory::VirtualAddress;
use bitflags::bitflags;
use spin::Mutex;

const NUM_IRQS: usize = 256;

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
    size: u16,            // size of the IDT (minus 1)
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
            ist: 0x0,      // by default, always use the current (kernel) stack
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

/// Identifies a slot (vector) in the [`InterruptDescriptorTable`] without binding a handler.
///
/// Vectors `0..=21` map to architectural x86-64 exceptions (skipping reserved vectors `9` and `15`).
/// [`External`](Self::External) maps `0..=223` to IDT vectors `32..=255`.
pub enum InterruptSlot {
    /// Vector 0 (`#DE`): Divide error.
    DivideError,
    /// Vector 1 (`#DB`): Debug exception.
    DebugException,
    /// Vector 2 (`NMI`): Non-maskable interrupt.
    NonMaskableInterrupt,
    /// Vector 3 (`#BP`): Breakpoint.
    Breakpoint,
    /// Vector 4 (`#OF`): Overflow.
    Overflow,
    /// Vector 5 (`#BR`): Bound range exceeded.
    BoundRangeExceeded,
    /// Vector 6 (`#UD`): Invalid opcode.
    InvalidOpcode,
    /// Vector 7 (`#NM`): Device not available.
    DeviceNotAvailable,
    /// Vector 8 (`#DF`): Double fault.
    DoubleFault,
    // CoprocessorSegmentOverrun,                           // reserved
    /// Vector 10 (`#TS`): Invalid TSS.
    InvalidTss,
    /// Vector 11 (`#NP`): Segment not present.
    SegmentNotPresent,
    /// Vector 12 (`#SS`): Stack-segment fault.
    StackSegmentFault,
    /// Vector 13 (`#GP`): General protection fault.
    GeneralProtection,
    /// Vector 14 (`#PF`): Page fault.
    PageFault,
    // IntelReserved,                                       // reserved
    /// Vector 16 (`#MF`): x87 floating-point exception.
    X87FpError,
    /// Vector 17 (`#AC`): Alignment check.
    AlignmentCheck,
    /// Vector 18 (`#MC`): Machine check.
    MachineCheck,
    /// Vector 19 (`#XM`/`#XF`): SIMD floating-point exception.
    SimdFpException,
    /// Vector 20 (`#VE`): Virtualization exception.
    VirtualizationException,
    /// Vector 21 (`#CP`): Control protection exception.
    ControlProtectionException,
    // ReservedForFutureUse(u8),                            // reserved
    /// User-defined or APIC external interrupt (`0..=223`, mapped to vectors `32..=255`).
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

/// Typed interrupt handler paired with its corresponding IDT vector.
///
/// Exceptions that push an error code use [`IntFuncWithErr`]; all other exceptions and
/// [`External`](Self::External) interrupts use [`IntFunc`].
pub enum InterruptDescriptorType {
    /// Vector 0 (`#DE`): Divide error handler.
    DivideError(IntFunc),
    /// Vector 1 (`#DB`): Debug exception handler.
    DebugException(IntFunc),
    /// Vector 2 (`NMI`): Non-maskable interrupt handler.
    NonMaskableInterrupt(IntFunc),
    /// Vector 3 (`#BP`): Breakpoint handler.
    Breakpoint(IntFunc),
    /// Vector 4 (`#OF`): Overflow handler.
    Overflow(IntFunc),
    /// Vector 5 (`#BR`): Bound range exceeded handler.
    BoundRangeExceeded(IntFunc),
    /// Vector 6 (`#UD`): Invalid opcode handler.
    InvalidOpcode(IntFunc),
    /// Vector 7 (`#NM`): Device not available handler.
    DeviceNotAvailable(IntFunc),
    /// Vector 8 (`#DF`): Double fault handler.
    DoubleFault(IntFuncWithErr),
    // CoprocessorSegmentOverrun(IntFunc),                  // reserved
    /// Vector 10 (`#TS`): Invalid TSS handler.
    InvalidTss(IntFuncWithErr),
    /// Vector 11 (`#NP`): Segment not present handler.
    SegmentNotPresent(IntFuncWithErr),
    /// Vector 12 (`#SS`): Stack-segment fault handler.
    StackSegmentFault(IntFuncWithErr),
    /// Vector 13 (`#GP`): General protection fault handler.
    GeneralProtection(IntFuncWithErr),
    /// Vector 14 (`#PF`): Page fault handler.
    PageFault(IntFuncWithErr),
    // IntelReserved(IntFunc),                              // reserved
    /// Vector 16 (`#MF`): x87 floating-point exception handler.
    X87FpError(IntFunc),
    /// Vector 17 (`#AC`): Alignment check handler.
    AlignmentCheck(IntFuncWithErr),
    /// Vector 18 (`#MC`): Machine check handler.
    MachineCheck(IntFunc),
    /// Vector 19 (`#XM`/`#XF`): SIMD floating-point exception handler.
    SimdFpException(IntFunc),
    /// Vector 20 (`#VE`): Virtualization exception handler.
    VirtualizationException(IntFunc),
    /// Vector 21 (`#CP`): Control protection exception handler.
    ControlProtectionException(IntFuncWithErr),
    // ReservedForFutureUse(u8, IntFunc),                   // reserved
    /// External interrupt handler (`0..=223`, mapped to IDT vectors `32..=255`).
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

/// Thread-safe 256-entry x86-64 Interrupt Descriptor Table (IDT).
impl InterruptDescriptorTable {
    /// Registers an interrupt handler with explicit gate type, privilege level, and optional IST stack.
    ///
    /// Updates the descriptor while interrupts are disabled on the current CPU and the table lock is held.
    /// Note that passing `ist: None` leaves any previously configured IST value unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`IdtError::InvalidDescriptorType`] if an [`InterruptDescriptorType::External`] index
    /// is greater than or equal to 224.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the handler matches the CPU's exception/interrupt ABI for that
    /// vector, remains valid for the lifetime of the IDT, and that any chosen `ist` stack exists in
    /// the active TSS.
    pub unsafe fn register_with_options(
        &self, descriptor_type: InterruptDescriptorType, gate_type: GateType, dpl_level: DplLevel, ist: Option<TssStackNumber>,
    ) -> Result<(), IdtError> {
        let (descriptor_index, func_addr) = descriptor_type.get_data()?;

        with_interrupts_disabled(|| {
            let idt = &mut *self.0.lock();
            let idt_entry = &mut idt[descriptor_index];
            idt_entry.set_fn(func_addr);
            idt_entry.set_gate_type(gate_type);
            idt_entry.set_dpl_level(dpl_level);

            if let Some(ist) = ist {
                idt_entry.set_ist(ist);
            }
        }, true);

        Ok(())
    }

    /// Registers an interrupt handler using default options ([`GateType::InterruptGate`] and [`DplLevel::Ring0`]).
    ///
    /// # Errors
    ///
    /// Returns [`IdtError::InvalidDescriptorType`] if an [`InterruptDescriptorType::External`] index
    /// is greater than or equal to 224.
    ///
    /// # Safety
    ///
    /// Same safety requirements as [`register_with_options`](Self::register_with_options).
    pub unsafe fn register(&self, descriptor_type: InterruptDescriptorType, ist: Option<TssStackNumber>) -> Result<(), IdtError> {
        unsafe {
            self.register_with_options(descriptor_type, GateType::InterruptGate, DplLevel::Ring0, ist)
        }
    }

    /// Clears the handler address and marks the descriptor at `slot` as not present.
    ///
    /// # Errors
    ///
    /// Returns [`IdtError::InvalidDescriptorType`] if [`InterruptSlot::External`] is greater than or
    /// equal to 224.
    ///
    /// # Safety
    ///
    /// The caller must ensure that no CPU can trigger `slot` concurrently with or after unregistration
    /// unless a fallback handler is in place.
    pub unsafe fn unregister(&self, slot: InterruptSlot) -> Result<(), IdtError> {
        let descriptor_index = slot.get_data()?;

        with_interrupts_disabled(|| {
            let idt = &mut *self.0.lock();
            let idt_entry = &mut idt[descriptor_index];
            idt_entry.unset_fn();
        }, true);

        Ok(())
    }

    /// Loads `self` as the current IDT via `lidt`.
    ///
    /// # Safety
    ///
    /// The caller must ensure that all present descriptors are valid for the active GDT and TSS.
    pub unsafe fn load(self: &'static Self) {
        with_interrupts_disabled(|| {
            let idt = &*self.0.lock();
            let idtr = IdtR {
                size: (size_of::<[InterruptDescriptor; NUM_IRQS]>() - 1) as u16,
                addr: idt as *const _ as VirtualAddress,
            };

            unsafe {
                asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags));
            }
        }, true);
    }
}

pub struct InterruptDescriptorTable(Mutex<[InterruptDescriptor; NUM_IRQS]>);

pub static IDT: InterruptDescriptorTable = InterruptDescriptorTable(Mutex::new([InterruptDescriptor::new(); NUM_IRQS]));
