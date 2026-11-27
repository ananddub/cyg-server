//! Buffers and creating or freeing a client.

use crate::core::ClientState;

#[unsafe(no_mangle)]
pub extern "C" fn cyg_client_alloc(len: i32) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(0) as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_dealloc(ptr: *mut u8, len: i32) {
    if !ptr.is_null() && len > 0 {
        unsafe { drop(Vec::from_raw_parts(ptr, 0, len as usize)) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn cyg_client_new() -> *mut ClientState {
    Box::into_raw(Box::new(ClientState::new()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_free(ptr: *mut ClientState) {
    if !ptr.is_null() {
        unsafe { drop(Box::from_raw(ptr)) };
    }
}
