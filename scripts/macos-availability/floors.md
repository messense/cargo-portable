# Public evidence for macOS system library floors

This is the source map for the 127 `/usr/lib` rules in
[macos-additions.json](../../crates/cross-sysroot/data/macos-additions.json).
Each row gives the provider, enforced macOS minimum and C names. Add **one**
leading underscore for Mach-O. The four framework rules are separate.
The [validation notes](README.md#review-a-deployment-floor) give the paired
builds and architecture checks. The stub generator needs no Apple SDK or
private runtime data.

Apple explicitly dates **78** matching APIs or entry points. For **47** more,
the baseline comes from public component history, not an Apple availability
promise. One XPC macro has indirect evidence and one libpcap rule uses a
later floor than Apple's annotation.

## libSystem

Apple dates 63 of these 64 names directly. The exception is the backing
object for an XPC macro. A date in a private header describes the symbol's
history, not a recommendation to use private API.

| Provider | Floor | C names | Apple source |
| --- | --- | --- | --- |
| libSystem | 11.3 | `mach_task_is_self` | [XNU mach_init.h](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/libsyscall/mach/mach/mach_init.h#L78-L79) |
| libSystem | 11.4 | `pthread_jit_write_with_callback_np` | [pthread.h](https://github.com/apple-oss-distributions/libpthread/blob/libpthread-539.100.4/include/pthread/pthread.h#L694-L699) |
| libSystem | 12.0 | `backtrace_async` | [Libc execinfo.h](https://github.com/apple-oss-distributions/Libc/blob/Libc-1752.120.2/gen/execinfo.h#L96-L97) |
| libSystem | 12.1 | `pthread_jit_write_freeze_callbacks_np` | [pthread.h](https://github.com/apple-oss-distributions/libpthread/blob/libpthread-539.100.4/include/pthread/pthread.h#L725-L727) |
| libSystem | 13.0 | `_dyld_get_dlopen_image_header` | [dyld_priv.h](https://github.com/apple-oss-distributions/dyld/blob/dyld-1378/include/mach-o/dyld_priv.h#L244-L248) explicitly dates the entry point. |
| libSystem | 13.0 | `freadlink` | [XNU unistd.h](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/sys/unistd.h#L192). Earlier exports do not lower this floor. |
| libSystem | 13.0 | `mkfifoat`, `mknodat` | [XNU stat.h](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/sys/stat.h#L575-L576) |
| libSystem | 14.0 | `malloc_type_malloc`, `malloc_type_calloc`, `malloc_type_free`, `malloc_type_realloc`, `malloc_type_valloc`, `malloc_type_aligned_alloc`, `malloc_type_posix_memalign` | [libmalloc declarations](https://github.com/apple-oss-distributions/libmalloc/blob/libmalloc-812.100.31/include/malloc/_malloc_type.h#L95-L109) |
| libSystem | 14.0 | `malloc_type_zone_malloc`, `malloc_type_zone_calloc`, `malloc_type_zone_free`, `malloc_type_zone_realloc`, `malloc_type_zone_valloc`, `malloc_type_zone_memalign` | [libmalloc zone declarations](https://github.com/apple-oss-distributions/libmalloc/blob/libmalloc-812.100.31/include/malloc/_malloc_type.h#L115-L126) |
| libSystem | 14.4 | `dispatch_allow_send_signals` | [libdispatch queue.h](https://github.com/apple-oss-distributions/libdispatch/blob/libdispatch-1542.100.32/dispatch/queue.h#L1827-L1831) |
| libSystem | 14.4 | `os_sync_wait_on_address`, `os_sync_wait_on_address_with_deadline`, `os_sync_wait_on_address_with_timeout`, `os_sync_wake_by_address_all`, `os_sync_wake_by_address_any` | [libplatform availability macro](https://github.com/apple-oss-distributions/libplatform/blob/libplatform-375.120.2/include/os/os_sync_wait_on_address.h#L38-L39) applied at lines 151, 207, 265, 336 and 367. |

### DNS-SD and XPC

Each name links to Apple's documentation. To verify a date, insert
`/tutorials/data` before `/documentation` in the link and append `.json`.
Check the C `metadata.externalID` and the macOS `introducedAt` in
`metadata.platforms`. Swift overlays can have different dates. In particular,
the `xpc_session_set_target_queue` C entry point dates to 14.0, even though
the Swift overlay lists 13.0.

| Provider | Floor | C names | Evidence |
| --- | --- | --- | --- |
| libSystem | 13.0 | [`DNSServiceAttributeCreate`](https://developer.apple.com/documentation/dnssd/dnsserviceattributecreate()), [`DNSServiceAttributeDeallocate`](https://developer.apple.com/documentation/dnssd/dnsserviceattributedeallocate(_:)), [`DNSServiceAttributeSetAAAAPolicy`](https://developer.apple.com/documentation/dnssd/dnsserviceattributesetaaaapolicy(_:_:)), [`DNSServiceAttributeSetTimestamp`](https://developer.apple.com/documentation/dnssd/dnsserviceattributesettimestamp(_:_:)), [`kDNSServiceAttributeAAAAFallback`](https://developer.apple.com/documentation/dnssd/kdnsserviceattributeaaaafallback) | DNS-SD attributes |
| libSystem | 13.0 | [`DNSServiceQueryRecordWithAttribute`](https://developer.apple.com/documentation/dnssd/dnsservicequeryrecordwithattribute(_:_:_:_:_:_:_:_:_:)), [`DNSServiceRegisterRecordWithAttribute`](https://developer.apple.com/documentation/dnssd/dnsserviceregisterrecordwithattribute(_:_:_:_:_:_:_:_:_:_:_:_:_:)), [`DNSServiceRegisterWithAttribute`](https://developer.apple.com/documentation/dnssd/dnsserviceregisterwithattribute(_:_:_:_:_:_:_:_:_:_:_:_:_:)), [`DNSServiceUpdateRecordWithAttribute`](https://developer.apple.com/documentation/dnssd/dnsserviceupdaterecordwithattribute(_:_:_:_:_:_:_:)), [`DNSServiceSendQueuedRequests`](https://developer.apple.com/documentation/dnssd/dnsservicesendqueuedrequests(_:)) | DNS-SD operations |
| libSystem | 12.0 | [`XPC_ACTIVITY_PREVENT_DEVICE_SLEEP`](https://developer.apple.com/documentation/xpc/xpc_activity_prevent_device_sleep), [`xpc_connection_copy_invalidation_reason`](https://developer.apple.com/documentation/xpc/xpc_connection_copy_invalidation_reason(_:)), [`xpc_connection_set_peer_code_signing_requirement`](https://developer.apple.com/documentation/xpc/xpc_connection_set_peer_code_signing_requirement(_:_:)) | XPC activity and connections |
| libSystem | 12.0 | `_xpc_error_peer_code_signing_requirement` | **Indirect.** [Apple DTS, November 2021](https://developer.apple.com/forums/thread/681053) confirms the [C macro](https://developer.apple.com/documentation/xpc/xpc_error_peer_code_signing_requirement-c.macro) in 12.0. Apple does not independently date the backing object there. |
| libSystem | 13.0 | [`xpc_session_activate`](https://developer.apple.com/documentation/xpc/xpc_session_activate), [`xpc_session_cancel`](https://developer.apple.com/documentation/xpc/xpc_session_cancel), [`xpc_session_copy_description`](https://developer.apple.com/documentation/xpc/xpc_session_copy_description), [`xpc_session_create_mach_service`](https://developer.apple.com/documentation/xpc/xpc_session_create_mach_service), [`xpc_session_create_xpc_service`](https://developer.apple.com/documentation/xpc/xpc_session_create_xpc_service) | XPC session lifecycle |
| libSystem | 13.0 | [`xpc_session_send_message`](https://developer.apple.com/documentation/xpc/xpc_session_send_message), [`xpc_session_send_message_with_reply_async`](https://developer.apple.com/documentation/xpc/xpc_session_send_message_with_reply_async), [`xpc_session_send_message_with_reply_sync`](https://developer.apple.com/documentation/xpc/xpc_session_send_message_with_reply_sync), [`xpc_session_set_cancel_handler`](https://developer.apple.com/documentation/xpc/xpc_session_set_cancel_handler), [`xpc_session_set_incoming_message_handler`](https://developer.apple.com/documentation/xpc/xpc_session_set_incoming_message_handler) | XPC messages and handlers |
| libSystem | 14.0 | [`xpc_listener_activate`](https://developer.apple.com/documentation/xpc/xpc_listener_activate), [`xpc_listener_cancel`](https://developer.apple.com/documentation/xpc/xpc_listener_cancel), [`xpc_listener_copy_description`](https://developer.apple.com/documentation/xpc/xpc_listener_copy_description), [`xpc_listener_create`](https://developer.apple.com/documentation/xpc/xpc_listener_create), [`xpc_listener_reject_peer`](https://developer.apple.com/documentation/xpc/xpc_listener_reject_peer), [`xpc_session_set_target_queue`](https://developer.apple.com/documentation/xpc/xpc_session_set_target_queue) | XPC listeners and target queue |
| libSystem | 14.4 | [`xpc_connection_set_peer_entitlement_exists_requirement`](https://developer.apple.com/documentation/xpc/xpc_connection_set_peer_entitlement_exists_requirement(_:_:)), [`xpc_connection_set_peer_entitlement_matches_value_requirement`](https://developer.apple.com/documentation/xpc/xpc_connection_set_peer_entitlement_matches_value_requirement(_:_:_:)), [`xpc_connection_set_peer_lightweight_code_requirement`](https://developer.apple.com/documentation/xpc/xpc_connection_set_peer_lightweight_code_requirement(_:_:)), [`xpc_connection_set_peer_platform_identity_requirement`](https://developer.apple.com/documentation/xpc/xpc_connection_set_peer_platform_identity_requirement(_:_:)), [`xpc_connection_set_peer_team_identity_requirement`](https://developer.apple.com/documentation/xpc/xpc_connection_set_peer_team_identity_requirement(_:_:)) | XPC connection requirements |
| libSystem | 14.4 | [`xpc_listener_set_peer_code_signing_requirement`](https://developer.apple.com/documentation/xpc/xpc_listener_set_peer_code_signing_requirement(_:_:)), [`xpc_session_set_peer_code_signing_requirement`](https://developer.apple.com/documentation/xpc/xpc_session_set_peer_code_signing_requirement(_:_:)) | XPC listener and session requirements |

## Other libraries with explicit Apple dates

| Provider | Floor | C names | Apple source |
| --- | --- | --- | --- |
| libform | 14.0 | `form_driver_w` | [form.h](https://github.com/apple-oss-distributions/ncurses/blob/ncurses-71.0.2/ncurses/form/form.h#L400-L405), in the wide-character build |
| libncurses | 14.0 | `tiparm`, `get_escdelay`, `is_pad`, `is_subwin`, `wgetdelay` | [curses.h.in](https://github.com/apple-oss-distributions/ncurses/blob/ncurses-71.0.2/ncurses/include/curses.h.in#L888-L965), unsuffixed ABI |
| libobjc | 13.0 | `objc_enumerateClasses` | [runtime.h](https://github.com/apple-oss-distributions/objc4/blob/objc4-866.9/runtime/runtime.h#L367-L376) |
| libxml2 | 13.0 | `xmlHashDefaultDeallocator`, `xmlPopOutputCallbacks` | [hash.h](https://github.com/apple-oss-distributions/libxml2/blob/libxml2-36.12/libxml2/include/libxml/hash.h#L114-L116) and [xmlIO.h](https://github.com/apple-oss-distributions/libxml2/blob/libxml2-36.12/libxml2/include/libxml/xmlIO.h#L220-L221) use the [13.0 macro](https://github.com/apple-oss-distributions/libxml2/blob/libxml2-36.12/Pregenerated%20Files/include/libxml/xmlversion.h#L529-L530). |
| libxslt | 13.0 | `xsltCompMatchClearCache`, `xsltDecimalFormatGetByQName`, `xsltFlagRVTs`, `xsltParseStylesheetUser` | [pattern.h](https://github.com/apple-oss-distributions/libxslt/blob/libxslt-19.4/libxslt/libxslt/pattern.h#L48-L49) and [xsltInternals.h](https://github.com/apple-oss-distributions/libxslt/blob/libxslt-19.4/libxslt/libxslt/xsltInternals.h#L1863-L1925) use the [13.0 macro](https://github.com/apple-oss-distributions/libxslt/blob/libxslt-19.4/Pregenerated%20Files/include/libxslt/xsltconfig.h#L182-L201). |
| libz | 14.0 | `crc32_combine_gen`, `crc32_combine_op` | Apple's zlib.h marks both [gen](https://github.com/apple-oss-distributions/zlib/blob/zlib-91/zlib/zlib.h#L1926-L1927) and [op](https://github.com/apple-oss-distributions/zlib/blob/zlib-91/zlib/zlib.h#L1792-L1793). |

### Where the public date is too early

| Provider | Floor | C name | Evidence |
| --- | --- | --- | --- |
| libpcap | 13.0 | `pcap_init` | Apple's [later declaration](https://github.com/apple-oss-distributions/libpcap/blob/libpcap-146/libpcap/pcap/pcap.h#L398-L399) uses a [12.1 macro](https://github.com/apple-oss-distributions/libpcap/blob/libpcap-146/libpcap/pcap/funcattrs.h#L193). Monterey still shipped [1.9.1](https://github.com/apple-oss-distributions/libpcap/blob/libpcap-110/libpcap/VERSION), without the function. Ventura's [1.10.1 implementation](https://github.com/apple-oss-distributions/libpcap/blob/libpcap-116/libpcap/pcap.c#L251-L263) agrees with the [observed export boundary](README.md#review-a-deployment-floor). |

## Floors inferred from component history

Compare the project tags in Apple's `release.json` before and after the
change. These are **source snapshots**, not a complete patch history. The
previous source release can differ from the last runtime control. In
particular, 12.0.1 is the first public Monterey sample, not proof about the
factory-only 12.0 build.

| Apple release manifests | Projects compared |
| --- | --- |
| [11.5](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-115/release.json) → [12.0.1](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-1201/release.json) | libarchive, curl, expat (no 11.6 manifest) |
| [12.2](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-122/release.json) → [12.3](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-123/release.json) | libffi |
| [12.5](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-125/release.json) → [13.0](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-130/release.json) | libarchive, curl, libpcap |
| [13.1](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-131/release.json) → [13.2](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-132/release.json) | curl |
| [13.5](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-135/release.json) → [14.0](https://github.com/apple-oss-distributions/distribution-macOS/blob/macos-140/release.json) | libiconv, ncurses |

| Provider | Floor | C names | Change in Apple's sources |
| --- | --- | --- | --- |
| libarchive | 12.0 | `archive_entry_digest`, `archive_entry_set_symlink_type`, `archive_entry_symlink_type` | Absent in libarchive-83.100.2, present in [libarchive-101 archive_entry.h](https://github.com/apple-oss-distributions/libarchive/blob/libarchive-101/libarchive/libarchive/archive_entry.h#L287-L412). |
| libarchive | 12.0 | `archive_libzstd_version`, `archive_match_set_inclusion_recursion`, `archive_read_support_filter_by_code`, `archive_read_support_filter_zstd`, `archive_read_support_format_rar5`, `archive_write_add_filter_zstd`, `archive_write_open2` | Same transition in [archive.h](https://github.com/apple-oss-distributions/libarchive/blob/libarchive-101/libarchive/libarchive/archive.h), lines 182, 425, 444, 458, 793, 829 and 1110. |
| libarchive | 13.0 | `archive_write_set_format_cpio_bin`, `archive_write_set_format_cpio_odc`, `archive_write_set_format_cpio_pwb` | [libarchive-103](https://github.com/apple-oss-distributions/libarchive/blob/libarchive-103/libarchive/libarchive/archive.h#L804-L805) → [libarchive-113](https://github.com/apple-oss-distributions/libarchive/blob/libarchive-113/libarchive/libarchive/archive.h#L805-L809) |
| libffi | 12.3 | `ffi_tramp_alloc`, `ffi_tramp_free`, `ffi_tramp_get_addr`, `ffi_tramp_is_supported`, `ffi_tramp_set_parms` | Missing in libffi-27. [libffi-30 declarations](https://github.com/apple-oss-distributions/libffi/blob/libffi-30/darwin/include/tramp.h#L35-L39) also have [fallback implementations](https://github.com/apple-oss-distributions/libffi/blob/libffi-30/src/tramp.c#L697-L729). Linking does not guarantee trampoline support. |
| libiconv | 14.0 | `__iconv`, `__iconv_free_list`, `__iconv_get_list`, `iconv_open_into` | [libiconv-64](https://github.com/apple-oss-distributions/libiconv/blob/libiconv-64/libiconv/include/iconv.h) → [libiconv-80.1.1](https://github.com/apple-oss-distributions/libiconv/blob/libiconv-80.1.1/citrus/iconv.h#L76-L94) |
| libncurses | 14.0 | `use_tioctl` | Missing in ncurses-61.140.2, [present in ncurses-71.0.2](https://github.com/apple-oss-distributions/ncurses/blob/ncurses-71.0.2/ncurses/include/curses.h.in#L792). The [14.0 annotation](https://github.com/apple-oss-distributions/ncurses/blob/ncurses-71.0.2/ncurses/include/curses.h.in#L1057-L1059) is for the distinct screen-specific variant. |

### Upstream APIs paired with macOS releases

Read `dyldCache` library versions, not command-line program versions, in
[macOSdb](https://github.com/starhaven-io/macOSdb/tree/1ece8752b1a955dcafeb6b6a0007d4483c08f35b/data/macos/releases)
(starhaven-io, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)).
The version comparisons below use the build pairs in the [validation table](README.md#review-a-deployment-floor).
[sources.lock](sources.lock) pins the component data and upstream snapshots.
Apple's manifests omit SQLite. For curl, compare the corresponding Apple
`curl/include/curl/curlver.h` versions with the `Added-in` field of each
[upstream manual page](https://github.com/curl/curl/tree/curl-8_14_1/docs/libcurl).

| Provider | Floor | C names | Component versions and upstream evidence |
| --- | --- | --- | --- |
| libcurl | 12.0 | `curl_multi_poll`, `curl_multi_wakeup`, `curl_easy_option_by_id`, `curl_easy_option_by_name`, `curl_easy_option_next` | [7.64.1](https://github.com/apple-oss-distributions/curl/blob/curl-121.100.3/curl/include/curl/curlver.h#L33) → [7.77.0](https://github.com/apple-oss-distributions/curl/blob/curl-132/curl/include/curl/curlver.h#L33). Poll appeared in 7.66.0, wakeup in 7.68.0, the option functions in 7.73.0. |
| libcurl | 13.0 | `curl_url_strerror`, `curl_easy_header`, `curl_easy_nextheader` | [7.79.1](https://github.com/apple-oss-distributions/curl/blob/curl-134/curl/include/curl/curlver.h#L33) → [7.84.0](https://github.com/apple-oss-distributions/curl/blob/curl-136.40.2/curl/include/curl/curlver.h#L35). URL errors appeared in 7.80.0, header functions in 7.83.0. |
| libcurl | 13.2 | `curl_ws_meta`, `curl_ws_recv`, `curl_ws_send` | [7.85.0](https://github.com/apple-oss-distributions/curl/blob/curl-136.60.4/curl/include/curl/curlver.h#L35) → [7.86.0](https://github.com/apple-oss-distributions/curl/blob/curl-136.80.2/curl/include/curl/curlver.h#L35). All three first appeared in 7.86.0, [even with WebSockets disabled](https://github.com/apple-oss-distributions/curl/blob/curl-136.80.2/curl/lib/ws.c#L725-L757). |
| libexpat | 11.6 | `XML_SetBillionLaughsAttackProtectionActivationThreshold`, `XML_SetBillionLaughsAttackProtectionMaximumAmplification` | [2.2.8](https://github.com/starhaven-io/macOSdb/blob/1ece8752b1a955dcafeb6b6a0007d4483c08f35b/data/macos/releases/11/macOS-11.5.2-20G95.json#L28-L33) → [2.4.1](https://github.com/starhaven-io/macOSdb/blob/1ece8752b1a955dcafeb6b6a0007d4483c08f35b/data/macos/releases/11/macOS-11.6-20G165.json#L28-L33). [Added in 2.4.0](https://github.com/libexpat/libexpat/blob/R_2_4_1/expat/lib/expat.h#L1027-L1037) under `XML_DTD`. Apple's [expat-28 configuration](https://github.com/apple-oss-distributions/expat/blob/expat-28/expat_config.h#L125) enables it, but does not date the 11.6 change. |
| libsqlite3 | 12.0 | `sqlite3_txn_state` | 3.32.3 → 3.36.0. Added in [3.34.0](https://sqlite.org/releaselog/3_34_0.html). |
| libsqlite3 | 12.3 | `sqlite3_autovacuum_pages`, `sqlite3_changes64`, `sqlite3_total_changes64` | 3.36.0 → [3.37.0](https://sqlite.org/releaselog/3_37_0.html). |
| libsqlite3 | 13.0 | `sqlite3_error_offset`, `sqlite3_vtab_distinct`, `sqlite3_vtab_in`, `sqlite3_vtab_in_first`, `sqlite3_vtab_in_next`, `sqlite3_vtab_rhs_value`, `sqlite3_db_name` | 3.37.0 → 3.39.4. [3.38.0](https://sqlite.org/releaselog/3_38_0.html) added the first six, including the [iterators](https://github.com/sqlite/sqlite/blob/98095e3949dd595ed2ded467a44f1f5697b51b4e/src/sqlite.h.in#L9682-L9731). [3.39.0](https://sqlite.org/releaselog/3_39_0.html) added the database name. |
