//! The GNU/Hurd ABI database, including HTL libpthread and the unversioned
//! MiG RPC libraries (`libmachuser.so.1` and `libhurduser.so.0.3`).

pub(super) static ABI: &[u8] = include_bytes!("../../data/hurd-gnu.cabi");
