//! Static libkrunfw ABI adapter. The kernel is linked as native C data.
use std::{alloc::{alloc_zeroed, Layout}, ffi::{c_char, c_void}, sync::OnceLock};

unsafe extern "C" {
    fn msd_bundled_get_kernel(load: *mut u64, entry: *mut u64, size: *mut usize) -> *const c_void;
}
struct Kernel { address: usize, load: u64, entry: u64, size: usize }
static KERNEL: OnceLock<Option<Kernel>> = OnceLock::new();

fn image() -> Option<Kernel> {
    let (mut load, mut entry, mut size) = (0, 0, 0);
    let source = unsafe { msd_bundled_get_kernel(&mut load, &mut entry, &mut size) };
    if source.is_null() || size == 0 { return None; }
    // WHP maps writable host pages. The original native bundle may be read-only.
    // Allocate an aligned, process-lifetime mapping, not a file on disk.
    let padded = size.checked_add(65535)? & !65535;
    let layout = Layout::from_size_align(padded, 65536).ok()?;
    let address = unsafe { alloc_zeroed(layout) };
    if address.is_null() { return None; }
    unsafe { std::ptr::copy_nonoverlapping(source.cast::<u8>(), address, size) };
    Some(Kernel { address: address as usize, load, entry, size })
}

/// Static ABI required by msb_krun. Each VM worker owns its own kernel mapping.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krunfw_get_kernel(
    _path: *const c_char, load: *mut u64, entry: *mut u64, size: *mut usize,
) -> *mut c_char {
    if load.is_null() || entry.is_null() || size.is_null() { return std::ptr::null_mut(); }
    let Some(kernel) = KERNEL.get_or_init(image).as_ref() else { return std::ptr::null_mut(); };
    unsafe { *load = kernel.load; *entry = kernel.entry; *size = kernel.size; }
    kernel.address as *mut c_char
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_kernel_is_mapped_and_aligned() {
        let (mut load, mut entry, mut size) = (0, 0, 0);
        let address = unsafe { krunfw_get_kernel(std::ptr::null(), &mut load, &mut entry, &mut size) };
        assert!(!address.is_null());
        assert_eq!(address as usize % 65536, 0);
        assert!(size > 1024 * 1024);
        assert_ne!(load, 0);
        assert_ne!(entry, 0);
    }
}
