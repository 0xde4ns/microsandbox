#[cfg(windows)]
pub mod runtime;
#[cfg(windows)]
pub mod model;
#[cfg(windows)]
mod firmware;

/// Keep the native firmware provider reachable in the final executable.
#[cfg(windows)]
pub fn link_firmware() {
    std::hint::black_box(firmware::krunfw_get_kernel as *const ());
}
