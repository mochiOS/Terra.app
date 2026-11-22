//! Exact provisional major-1 C layouts from mochiOS/libs/mochios/webkit.h.
//! Pointers are used only on the engine worker; borrowed data is copied there.
use std::ffi::c_void;
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Bytes {
    pub data: *const u8,
    pub len: usize,
}
impl Bytes {
    pub fn new(s: &str) -> Self {
        Self {
            data: s.as_ptr(),
            len: s.len(),
        }
    }
}
#[repr(C)]
pub(super) struct Notification {
    pub size: u32,
    pub kind: u32,
    pub view: u64,
    pub navigation: u64,
    pub status: u32,
    pub history: u32,
    pub text: Bytes,
}
#[repr(C)]
pub(super) struct Options {
    pub size: u32,
    pub reserved: u32,
    pub user: *mut c_void,
    pub wake: Option<unsafe extern "C" fn(*mut c_void)>,
    pub event: Option<unsafe extern "C" fn(*mut c_void, *const Notification)>,
    pub process_user: *mut c_void,
    pub launch: Option<unsafe extern "C" fn(*mut c_void, *const ProcessRequest, *mut i32) -> u32>,
    pub terminate: Option<unsafe extern "C" fn(*mut c_void, i32) -> u32>,
}
#[repr(C)]
pub(super) struct ProcessRequest {
    pub size: u32,
    pub kind: u32,
    pub identifier: u64,
    pub socket: i32,
    pub reserved: u32,
}
#[repr(C)]
pub(super) struct Operation {
    pub size: u32,
    pub kind: u32,
    pub navigation: u64,
    pub text: Bytes,
    pub value: f64,
}
#[repr(C)]
pub(super) struct Input {
    pub size: u32,
    pub kind: u32,
    pub flags: u32,
    pub modifiers: u32,
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
    pub key: u32,
    pub button: u32,
    pub text: Bytes,
    pub start: u32,
    pub end: u32,
}
#[repr(C)]
pub(super) struct Frame {
    pub size: u32,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub len: usize,
    pub pixels: *const u8,
    pub scale: f64,
    pub serial: u64,
    pub reference: *mut c_void,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Api {
    pub size: u32,
    pub major: u32,
    pub features: u64,
    pub create: Option<unsafe extern "C" fn(*const Options, *mut *mut c_void) -> u32>,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    pub dispatch: Option<unsafe extern "C" fn(*mut c_void, u32) -> u32>,
    pub view_create: Option<unsafe extern "C" fn(*mut c_void, u64, *mut *mut c_void) -> u32>,
    pub view_destroy: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    pub command: Option<unsafe extern "C" fn(*mut c_void, *const Operation) -> u32>,
    pub resize: Option<unsafe extern "C" fn(*mut c_void, u32, u32, f64) -> u32>,
    pub input: Option<unsafe extern "C" fn(*mut c_void, *const Input) -> u32>,
    pub acquire: Option<unsafe extern "C" fn(*mut c_void, *mut Frame) -> u32>,
    pub release: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32>,
    pub file_choose: Option<unsafe extern "C" fn(*mut c_void, u64, Bytes, Bytes, u32) -> u32>,
    pub download_control: Option<unsafe extern "C" fn(*mut c_void, u64, u32) -> u32>,
    pub download_read:
        Option<unsafe extern "C" fn(*mut c_void, u64, u64, *mut u8, usize, *mut usize) -> u32>,
}
impl Api {
    pub const V1_SIZE: usize = 96;
    /// Copies the complete historical prefix and only complete optional fields.
    /// The caller supplies a library-owned ABI table that remains linked.
    pub unsafe fn copy_from_library(table: *const Api) -> Option<Self> {
        if table.is_null() {
            return None;
        }
        let size = unsafe { std::ptr::read(table.cast::<u32>()) } as usize;
        if size < Self::V1_SIZE {
            return None;
        }
        let mut result = std::mem::MaybeUninit::<Api>::zeroed();
        let count = if size >= size_of::<Api>() {
            size_of::<Api>()
        } else {
            Self::V1_SIZE
        };
        unsafe {
            std::ptr::copy_nonoverlapping(
                table.cast::<u8>(),
                result.as_mut_ptr().cast::<u8>(),
                count,
            );
        }
        // Every scalar and Option<function pointer> admits zero. An incomplete
        // optional extension is left entirely None, never partially copied.
        Some(unsafe { result.assume_init() })
    }
    pub fn compatible(&self) -> bool {
        self.size as usize >= Self::V1_SIZE
            && self.major == 1
            && self.features & 1 != 0
            && self.create.is_some()
            && self.destroy.is_some()
            && self.dispatch.is_some()
            && self.view_create.is_some()
            && self.view_destroy.is_some()
            && self.command.is_some()
            && self.resize.is_some()
            && self.input.is_some()
            && self.acquire.is_some()
            && self.release.is_some()
            && (self.features & 16 == 0 || (self.size as usize >= size_of::<Self>() && self.file_choose.is_some() && self.download_control.is_some() && self.download_read.is_some()))
    }
}
