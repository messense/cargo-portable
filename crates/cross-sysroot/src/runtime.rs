//! Rust helpers compiled into runtime archives. Keep the inventory path next
//! to the embedded source, including helpers defined inline by a target.
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::{Toolchain, ar};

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

/// Small helper sets compile in declaration order. FreeBSD ARM appends
/// assembly members after the Rust helpers.
pub(crate) fn archive(
    tc: &Toolchain,
    triple: &str,
    work: &Path,
    path: &Path,
    helpers: &[Helper],
    assembly: &[(&str, &str)],
) -> Result<()> {
    let mut objects = Vec::with_capacity(helpers.len() + assembly.len());
    for helper in helpers {
        objects.push(tc.compile_obj(triple, helper.src, work, helper.name)?);
    }
    for (name, asm) in assembly {
        objects.push(tc.assemble(triple, asm, work, name)?);
    }
    write(path, &objects)
}

/// Preserve the producer's order, including glibc's preassigned worker slots.
pub(crate) fn write(path: &Path, objects: &[PathBuf]) -> Result<()> {
    let members = objects
        .iter()
        .map(|obj| {
            Ok((
                obj.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(obj)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    ar::write(path, &members, ar::Kind::Gnu)
}

/// Materialize `include!(concat!(env!("OUT_DIR"), "/..."))` source tables.
pub(crate) fn write_embedded_files(dir: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    fs::create_dir_all(dir)?;
    for &(name, bytes) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
    }
    Ok(())
}
