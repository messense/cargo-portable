//! Public APIs missing from Zig's FreeBSD lists. Names from FreeBSD src
//! releng/14.0 and releng/15.0, lib/lib*/{libgeom,kvm,memstat,devstat}.h
//! and lib/libprocstat/Symbol.map. Only procstat versions its symbols.

use super::{Abilists, Kind, Lib, Picked, lib};

pub(super) const EXTRA: &[Lib] = &[
    lib("geom", 5),
    lib("kvm", 7),
    lib("memstat", 3),
    lib("devstat", 7),
    lib("procstat", 1),
];

pub(super) fn symbols(name: &str, abi: &Abilists, tv: usize) -> Vec<(Kind, String, Picked)> {
    let mut out = Vec::new();
    let functions = match name {
        "geom" => {
            "geom_stats_close geom_stats_resync geom_stats_open geom_stats_snapshot_get
            geom_stats_snapshot_free geom_stats_snapshot_timestamp geom_stats_snapshot_reset
            geom_stats_snapshot_next geom_getxml geom_getxml_geom geom_lookupid geom_xml2tree
            geom_gettree geom_gettree_geom geom_deletetree gctl_dump gctl_free gctl_get_handle
            gctl_issue gctl_add_param gctl_ro_param gctl_rw_param g_open g_close g_mediasize
            g_sectorsize g_stripeoffset g_stripesize g_flush g_delete g_get_ident g_get_name
            g_open_by_ident g_device_path g_providername"
        }
        "kvm" => {
            "kvm_close kvm_dpcpu_setcpu kvm_getargv kvm_getcptime kvm_getenvv kvm_geterr
            kvm_getloadavg kvm_getmaxcpu kvm_getncpus kvm_getpcpu kvm_counter_u64_fetch
            kvm_getprocs kvm_getswapinfo kvm_native kvm_nlist kvm_nlist2 kvm_open kvm_openfiles
            kvm_open2 kvm_read kvm_read_zpcpu kvm_read2 kvm_write kvm_kerndisp kvm_walk_pages"
        }
        "memstat" => {
            "memstat_strerror memstat_mtl_alloc memstat_mtl_first memstat_mtl_next
            memstat_mtl_find memstat_mtl_free memstat_mtl_geterror memstat_sysctl_all
            memstat_sysctl_malloc memstat_sysctl_uma memstat_kvm_all memstat_kvm_malloc
            memstat_kvm_uma memstat_malloc_zone_get_count memstat_malloc_zone_get_size
            memstat_malloc_zone_used memstat_get_name memstat_get_allocator memstat_get_countlimit
            memstat_get_byteslimit memstat_get_sizemask memstat_get_size memstat_get_rsize
            memstat_get_memalloced memstat_get_memfreed memstat_get_numallocs memstat_get_numfrees
            memstat_get_bytes memstat_get_count memstat_get_free memstat_get_failures
            memstat_get_sleeps memstat_get_xdomain memstat_get_caller_pointer
            memstat_set_caller_pointer memstat_get_caller_uint64 memstat_set_caller_uint64
            memstat_get_zonefree memstat_get_kegfree memstat_get_percpu_memalloced
            memstat_get_percpu_memfreed memstat_get_percpu_numallocs memstat_get_percpu_numfrees
            memstat_get_percpu_sizemask memstat_get_percpu_caller_pointer
            memstat_set_percpu_caller_pointer memstat_get_percpu_caller_uint64
            memstat_set_percpu_caller_uint64 memstat_get_percpu_free"
        }
        "devstat" => {
            out.push((
                Kind::Object,
                "devstat_errbuf".into(),
                Picked {
                    unversioned: Some((0, false, 2048)),
                    ..Picked::default()
                },
            ));
            "devstat_getnumdevs devstat_getgeneration devstat_getversion devstat_checkversion
            devstat_getdevs devstat_selectdevs devstat_buildmatch devstat_compute_statistics
            devstat_compute_etime"
        }
        "procstat" => {
            for (minor, names) in [
                (2, "close freefiles freeprocs get_pipe_info getfiles getprocs open_kvm open_sysctl"),
                (3, "freeargv freeauxv freeenvv freegroups freekstack freevmmap getargv getauxv
                    getenvv getgroups getkstack getosrel getpathname getrlimit getumask getvmmap open_core"),
                (5, "freeptlwpinfo getptlwpinfo get_sem_info get_shm_info get_socket_info"),
                (6, "get_pts_info get_vnode_info"),
                (7, "getadvlock freeadvlock"),
                (8, "get_kqueue_info getrlimitusage freekqinfo freerlimitusage"),
            ] {
                if let Some(vi) = abi.versions[..=tv].iter().position(|&v| v == (1, minor)) {
                    for name in names.split_whitespace() {
                        out.push((Kind::Function, format!("procstat_{name}"), Picked {
                            versioned: vec![(vi, false, 0)], unversioned: None
                        }));
                    }
                }
            }
            return out;
        }
        _ => unreachable!(),
    };
    for name in functions.split_whitespace() {
        out.push((
            Kind::Function,
            name.into(),
            Picked {
                unversioned: Some((0, false, 0)),
                ..Picked::default()
            },
        ));
    }
    out
}
