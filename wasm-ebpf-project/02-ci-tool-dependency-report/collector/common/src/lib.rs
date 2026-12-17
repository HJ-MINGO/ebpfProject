#![no_std]
pub const FILENAME_LEN: usize = 256;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct ExecEvent { pub pid: u32, pub filename: [u8; FILENAME_LEN] }
impl ExecEvent { pub const BYTE_LEN: usize = core::mem::size_of::<Self>(); }
