//! MinGW's POSIX stat names now encode both time_t and off_t widths. The
//! matching fixed-width MSVCRT entry points use the same struct layouts.
#![no_std]

macro_rules! forward {
    ($name:ident, $arg:ty) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(input: $arg, buf: *mut u8) -> i32 {
            unsafe extern "C" {
                #[link_name = concat!("_", stringify!($name))]
                fn crt(input: $arg, buf: *mut u8) -> i32;
            }
            unsafe { crt(input, buf) }
        }
    };
}

forward!(stat64i32, *const u8);
forward!(fstat64i32, i32);
forward!(wstat64i32, *const u16);
forward!(stat64, *const u8);
forward!(fstat64, i32);
forward!(wstat64, *const u16);

// Only 32-bit Windows supports _USE_32BIT_TIME_T.
#[cfg(target_pointer_width = "32")]
mod time32 {
    forward!(stat32, *const u8);
    forward!(fstat32, i32);
    forward!(wstat32, *const u16);
    forward!(stat32i64, *const u8);
    forward!(fstat32i64, i32);
    forward!(wstat32i64, *const u16);
}
