use core::{marker::PhantomData, mem::size_of};
use crate::interrupts::tss::TssStackNumber;
use crate::memory::VirtualAddress;
use bitflags::bitflags;
use spin::Mutex;

const NUM_IRQS: usize = 256;

// static IDT asserts
const _: () = assert!(size_of::<InterruptDescriptor<IntFunc>>() == size_of::<InterruptDescriptor<IntFuncWithErr>>());
const _: () = assert!(size_of::<InterruptDescriptorTableInner>() / size_of::<InterruptDescriptor<IntFunc>>() == NUM_IRQS);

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

pub trait InterruptFunc {
    fn to_virt_addr(self) -> VirtualAddress;
}

impl InterruptFunc for IntFunc {
    fn to_virt_addr(self) -> VirtualAddress {
        self as VirtualAddress
    }
}

impl InterruptFunc for IntFuncWithErr {
    fn to_virt_addr(self) -> VirtualAddress {
        self as VirtualAddress
    }
}

// this represents en entry on the IDT
// https://wiki.osdev.org/Interrupt_Descriptor_Table#Gate_Descriptor_2
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InterruptDescriptor<F: InterruptFunc> {
    offset_1: u16,  // offset bits 0..15
    selector: u16,  // a code segment selector in GDT or LDT
    ist: u8,        // bits 0..2 holds Interrupt Stack Table offset, rest of bits zero.
    type_attrs: u8, // gate type, dpl, and p fields
    offset_2: u16,  // offset bits 16..31
    offset_3: u32,  // offset bits 32..63
    zero: u32,      // reserved

    _func: PhantomData<F>,
}

impl<F: InterruptFunc> InterruptDescriptor<F> {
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
            ist: 0x00, // by default, always use the current (kernel) stack
            type_attrs: GateType::InterruptGate as _,
            offset_2: 0x0000,
            offset_3: 0x0000,
            zero: 0x00000000,

            _func: PhantomData,
        }
    }

    #[allow(clippy::identity_op)]
    /// Sets the fn addr and the 'present' bit.
    pub fn set_fn(&mut self, func: F) {
        let addr = func.to_virt_addr();
        self.offset_1 = (addr >> 00) as u16 & 0xFFFF;
        self.offset_2 = (addr >> 16) as u16 & 0xFFFF;
        self.offset_3 = (addr >> 32) as u32 & 0xFFFFFFFF;

        // set the present flag
        self.type_attrs |= 0b1000_0000;
    }

    /// Sets the gate type.
    pub fn set_gate_type(&mut self, gate_type: GateType) {
        self.type_attrs = (self.type_attrs & !GATE_TYPE_MASK) | gate_type as u8;
    }

    /// Sets the DPL level.
    pub fn set_dpl_level(&mut self, dpl_level: DplLevel) {
        self.type_attrs = (self.type_attrs & !DPL_LEVEL_MASK) | dpl_level as u8;
    }

    /// Sets the IST index (the stack to use).
    pub fn set_ist(&mut self, ist: TssStackNumber) {
        self.ist = ist as u8 + 1;
    }
}

#[repr(C)]
struct InterruptDescriptorTableInner {
    divide_error                : InterruptDescriptor<IntFunc>,
    debug_exception             : InterruptDescriptor<IntFunc>,
    non_maskable_interrupt      : InterruptDescriptor<IntFunc>,
    breakpoint                  : InterruptDescriptor<IntFunc>,
    overflow                    : InterruptDescriptor<IntFunc>,
    bound_range_exceeded        : InterruptDescriptor<IntFunc>,
    invalid_opcode              : InterruptDescriptor<IntFunc>,
    device_not_available        : InterruptDescriptor<IntFunc>,
    double_fault                : InterruptDescriptor<IntFuncWithErr>,
    coprocessor_segment_overrun : InterruptDescriptor<IntFunc>,          // reserved
    invalid_tss                 : InterruptDescriptor<IntFuncWithErr>,
    segment_not_present         : InterruptDescriptor<IntFuncWithErr>,
    stack_segment_fault         : InterruptDescriptor<IntFuncWithErr>,
    general_protection          : InterruptDescriptor<IntFuncWithErr>,
    page_fault                  : InterruptDescriptor<IntFuncWithErr>,
    intel_reserved              : InterruptDescriptor<IntFunc>,          // reserved
    x87_fp_error                : InterruptDescriptor<IntFunc>,
    alignment_check             : InterruptDescriptor<IntFuncWithErr>,
    machine_check               : InterruptDescriptor<IntFunc>,
    simd_fp_exception           : InterruptDescriptor<IntFunc>,
    virtualization_exception    : InterruptDescriptor<IntFunc>,
    control_protection_exception: InterruptDescriptor<IntFuncWithErr>,
    reserved_for_future_use     : [InterruptDescriptor<IntFunc>; 10],    // reserved
    interrupt                   : [InterruptDescriptor<IntFunc>; 224],   // external interrupts (PIC/APIC)
}

impl InterruptDescriptorTableInner {
    #[allow(rustdoc::private_intra_doc_links)]
    /// Creates a new `InterruptDescriptorTable` where every entry is comes from [`InterruptDescriptor::new()`].
    const fn new() -> Self {
        InterruptDescriptorTableInner {
            divide_error                : InterruptDescriptor::new(),
            debug_exception             : InterruptDescriptor::new(),
            non_maskable_interrupt      : InterruptDescriptor::new(),
            breakpoint                  : InterruptDescriptor::new(),
            overflow                    : InterruptDescriptor::new(),
            bound_range_exceeded        : InterruptDescriptor::new(),
            invalid_opcode              : InterruptDescriptor::new(),
            device_not_available        : InterruptDescriptor::new(),
            double_fault                : InterruptDescriptor::new(),
            coprocessor_segment_overrun : InterruptDescriptor::new(),          // reserved
            invalid_tss                 : InterruptDescriptor::new(),
            segment_not_present         : InterruptDescriptor::new(),
            stack_segment_fault         : InterruptDescriptor::new(),
            general_protection          : InterruptDescriptor::new(),
            page_fault                  : InterruptDescriptor::new(),
            intel_reserved              : InterruptDescriptor::new(),          // reserved
            x87_fp_error                : InterruptDescriptor::new(),
            alignment_check             : InterruptDescriptor::new(),
            machine_check               : InterruptDescriptor::new(),
            simd_fp_exception           : InterruptDescriptor::new(),
            virtualization_exception    : InterruptDescriptor::new(),
            control_protection_exception: InterruptDescriptor::new(),
            reserved_for_future_use     : [InterruptDescriptor::new(); 10],    // reserved
            interrupt                   : [InterruptDescriptor::new(); 224],   // external interrupts (PIC/APIC)
        }
    }
}

pub struct InterruptDescriptorTable(Mutex<InterruptDescriptorTableInner>);

pub enum IdtError {
    InvalidDescriptorType,
}

// TODO: document this
pub enum InterruptDescriptorType<F: InterruptFunc> {
    DivideError(F),
    DebugException,
    NonMaskableInterrupt,
    Breakpoint,
    Overflow,
    BoundRangeExceeded,
    InvalidOpcode,
    DeviceNotAvailable,
    DoubleFault,
    // CoprocessorSegmentOverrun,   // reserved
    InvalidTss,
    SegmentNotPresent,
    StackSegmentFault,
    GeneralProtection,
    PageFault,
    // IntelReserved,               // reserved
    X87FpError,
    AlignmentCheck,
    MachineCheck,
    SimdFpException,
    VirtualizationException,
    ControlProtectionException,
    // ReservedForFutureUse(u8),    // reserved
    External(u8),
}

impl<F: InterruptFunc> InterruptDescriptorType<F> {
    fn descriptor_index(&self) -> Result<u8, IdtError> {
        match self {
            Self::DivideError(_)               => Ok(0),
            Self::DebugException               => Ok(1),
            Self::NonMaskableInterrupt         => Ok(2),
            Self::Breakpoint                   => Ok(3),
            Self::Overflow                     => Ok(4),
            Self::BoundRangeExceeded           => Ok(5),
            Self::InvalidOpcode                => Ok(6),
            Self::DeviceNotAvailable           => Ok(7),
            Self::DoubleFault                  => Ok(8),
            // Self::CoprocessorSegmentOverrun => Ok(9),    // reserved
            Self::InvalidTss                   => Ok(10),
            Self::SegmentNotPresent            => Ok(11),
            Self::StackSegmentFault            => Ok(12),
            Self::GeneralProtection            => Ok(13),
            Self::PageFault                    => Ok(14),
            // Self::IntelReserved             => Ok(15),   // reserved
            Self::X87FpError                   => Ok(16),
            Self::AlignmentCheck               => Ok(17),
            Self::MachineCheck                 => Ok(18),
            Self::SimdFpException              => Ok(19),
            Self::VirtualizationException      => Ok(20),
            Self::ControlProtectionException   => Ok(21),
            // Self::ReservedForFutureUse(i)   => {         // reserved
            //  if *i >= 10 {
            //      return Err(IdtError::InvalidDescriptorType);
            //  }
            // 
            //  Ok(22 + i)
            // },
            Self::External(i)             => {
                if *i >= 224 {
                    return Err(IdtError::InvalidDescriptorType);
                }

                Ok(31 + i)
            },
        }
    }
}

// IDT.register(InterruptDescriptorType::DoubleFault(double_fault_handler))
// IDT.register(InterruptDescriptorType::External(11), ps2_port1_handler)

// TODO: make error enum
impl InterruptDescriptorTable {
    pub fn register(&self, interrupt_descriptor_type: InterruptDescriptorType<impl InterruptFunc>, func: impl InterruptFunc) -> Result<(), IdtError> {
        let descriptor_index = interrupt_descriptor_type.descriptor_index()?;

        let idt = &mut *self.0.lock();
        Ok(())
    }

    // TODO: new load mechanism
    // /// Loads `self` as the current IDT.
    // /// 
    // /// This does not enable/disable interrupts.
    // /// 
    // /// # Safety
    // /// 
    // /// The caller must ensure that `self` is a valid IDT and interrupts **should** be
    // /// disabled before loading the IDT and enabled again afterwards.  
    // pub unsafe fn load(self: Box<InterruptDescriptorTable>) {
    //     let idtr = IdtR {
    //         size: (size_of::<InterruptDescriptorTable>() - 1) as u16,
    //         addr: Box::leak(self) as *const InterruptDescriptorTable as VirtualAddress,
    //     };
    //     unsafe {
    //         asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags));
    //     }
    // }
}

pub static IDT: InterruptDescriptorTable = InterruptDescriptorTable(Mutex::new(InterruptDescriptorTableInner::new()));
