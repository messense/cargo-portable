//! Rust helpers compiled into runtime archives. Keep the inventory path next
//! to the embedded source, including helpers defined inline by a target.
#[derive(Clone, Copy)]
pub(crate) struct Helper {
    pub name: &'static str,
    pub src: &'static str,
    pub path: &'static str,
}

macro_rules! helper {
    ($name:literal) => {
        Helper {
            name: $name,
            src: include_str!(concat!("rt/", $name, ".rs")),
            path: concat!("rt/", $name, ".rs"),
        }
    };
}

pub(crate) const ATOMIC: Helper = helper!("atomic");
pub(crate) const ARM_SYNC: Helper = helper!("arm_sync");
pub(crate) const CLEAR_CACHE: Helper = helper!("clear_cache");
pub(crate) const CPU_MODEL: Helper = helper!("cpu_model");
pub(crate) const EMUTLS: Helper = helper!("emutls");
pub(crate) const LONG_DOUBLE: Helper = helper!("long_double");
pub(crate) const PERSONALITY: Helper = helper!("personality");
pub(crate) const ARM_EH: Helper = Helper {
    name: "eh_personality",
    src: crate::glibc::ARM_EH_PERSONALITY,
    path: "glibc.rs",
};
pub(crate) const STACK_CHK: Helper = Helper {
    name: "stack_chk_fail_local",
    src: crate::musl::STACK_CHK_FAIL_LOCAL,
    path: "musl.rs",
};
