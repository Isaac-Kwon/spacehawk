## M0 feasibility checks

- Windows: Windows Server 2025 Datacenter, 24H2, build 26100.34034
- Elevated session: True
- Primary screen: 1024x768
- WindowsAppRuntime packages: Microsoft.WindowsAppRuntime.CBS.1.6_6000.690.32.100_x64__8wekyb3d8bbwe, Microsoft.WindowsAppRuntime.CBS.1.8_8000.694.2228.100_x64__8wekyb3d8bbwe, Microsoft.WindowsAppRuntime.2_2.6.4.0_x64__8wekyb3d8bbwe
- Recycle Bin settings: {6dac14b4-03cf-40bc-a178-4e89b2c5c4a0} NukeOnDelete=0, {d48fecaa-0000-0000-0000-100000000000} NukeOnDelete=0
- Note: Mouse input is injected with the WinRT InputInjector

HAZARD: `DeleteAsync` deleted the test file permanently instead of moving it to the Recycle Bin. This is the finding of section 4 of docs/feasibility.md and does not fail the run.

| Check | Status | Reason or key facts |
|---|---|---|
| boot-sector | PASS | drive: C:; boot_region_bytes: 4096; filesystem: NTFS; oem_id: NTFS; bytes_per_sector: 512; sectors_per_cluster: 8; bytes_per_cluster: 4096; total_sectors: 314335198; total_clusters: 39291899; mft_lcn: 786432; mft_mirror_lcn: 2; bytes_per_file_record: 1024; bytes_per_index_record: 4096; volume_serial... |
| volume-props | PASS | drive: C:; capacity_bytes: 160939618304; capacity_human: 149.8 GiB; free_bytes: 28734525440; free_human: 26.7 GiB; query_time_us: 41085 |
| alloc-size | PASS | directory: C:\Users\runneradmin\AppData\Local\Temp\spacehawk-feas-alloc-6416-1798193169215959300; normal_logical_bytes: 100000; normal_attributes: 0x00000020; normal_sparse_attribute: no; normal_allocated_bytes: 102400; normal_query_us: 36000; tiny_logical_bytes: 10; tiny_attributes: 0x00000020; tin... |
| recycle-profile | PASS | test_file: C:\Users\runneradmin\spacehawk-feas-recycle-2036-1798193169370641000\spacehawk-recycle-test-2036-1798193169370875200.txt; test_file_bytes: 48; elevated: yes; bin_listed: yes; bin_user_dirs: 3 (3 readable); bin_index_files_before: 0; delete_elapsed_ms: 97; file_removed: yes; entry_search_m... |
| recycle-profile-standard | PASS | test_file: C:\Users\runneradmin\spacehawk-feas-recycle-2420-1798193169712722700\spacehawk-recycle-test-2420-1798193169713020900.txt; test_file_bytes: 48; elevated: no; bin_listed: yes; bin_user_dirs: 3 (3 readable); bin_index_files_before: 1; delete_elapsed_ms: 94; file_removed: yes; entry_search_ms... |
| recycle-outdir | PASS | test_file: D:\a\spacehawk\spacehawk\feasibility-out\spacehawk-feas-recycle-8900-1798193170118192500\spacehawk-recycle-test-8900-1798193170118307500.txt; test_file_bytes: 48; elevated: yes; bin_listed: yes; bin_user_dirs: 1 (1 readable); bin_index_files_before: 0; delete_elapsed_ms: 67; file_removed:... |
| recycle-temp | HAZARD | permanent deletion instead of the Recycle Bin: deleted but not found in the Recycle Bin (possible permanent deletion) |
| recycle-temp-standard | HAZARD | permanent deletion instead of the Recycle Bin: deleted but not found in the Recycle Bin (possible permanent deletion) |
| recycle-localappdata | HAZARD | permanent deletion instead of the Recycle Bin: deleted but not found in the Recycle Bin (possible permanent deletion) |
| recycle-roaming | HAZARD | permanent deletion instead of the Recycle Bin: deleted but not found in the Recycle Bin (possible permanent deletion) |
| virtual-list | PASS | control: repeater; mode: auto; rows_total: 1000000; row_height: 32; key_calls: 1000000; rows_built: 111; rows_built_initial: 23; min_index_seen: 0; max_index_seen: 999999; ms_to_first_rows: 376; scroll_middle_reached: yes; scroll_middle_offset: 16000000; scroll_middle_extent_height: 32000000; scroll... |
| bitmap-4k | PASS | bitmap_width: 3840; bitmap_height: 2160; buffer_bytes: 33177600; ms_fill_buffer: 20.578; ms_create_bitmap: 11.851; draws: 121; frames_presented: 121; us_draw_avg: 108; us_draw_max: 11861; device_recreations: 0; canvas_width: 1028.0; canvas_height: 720.0; canvas_scale: 1.00; pointer_events: 5; pointe... |
| spacehawk-smoke | PASS | still running after 8 s, main window title 'spacehawk' |

<details>
<summary>boot-sector: PASS</summary>

````text
check: boot-sector
drive: C:
boot_region_bytes: 4096
filesystem: NTFS
oem_id: NTFS
bytes_per_sector: 512
sectors_per_cluster: 8
bytes_per_cluster: 4096
total_sectors: 314335198
total_clusters: 39291899
mft_lcn: 786432
mft_mirror_lcn: 2
bytes_per_file_record: 1024
bytes_per_index_record: 4096
volume_serial: 0x7E7092377091F5DD
volume_size_bytes: 160939621376
mft_offset_bytes: 3221225472
mft_record0_read_bytes: 1024
mft_record0_signature: FILE
winrt_capacity_bytes: 160939618304
boot_minus_winrt_bytes: 3072
RESULT: PASS
````

</details>

<details>
<summary>volume-props: PASS</summary>

````text
check: volume-props
drive: C:
capacity_bytes: 160939618304
capacity_human: 149.8 GiB
free_bytes: 28734525440
free_human: 26.7 GiB
query_time_us: 41085
RESULT: PASS
````

</details>

<details>
<summary>alloc-size: PASS</summary>

````text
check: alloc-size
directory: C:\Users\runneradmin\AppData\Local\Temp\spacehawk-feas-alloc-6416-1798193169215959300
normal_logical_bytes: 100000
normal_attributes: 0x00000020
normal_sparse_attribute: no
normal_allocated_bytes: 102400
normal_query_us: 36000
tiny_logical_bytes: 10
tiny_attributes: 0x00000020
tiny_sparse_attribute: no
tiny_allocated_bytes: 0
tiny_query_us: 7022
sparse_logical_bytes: 1073741824
sparse_attributes: 0x00000220
sparse_sparse_attribute: yes
sparse_allocated_bytes: 65536
sparse_query_us: 2971
temp_dir_removed: yes
RESULT: PASS
````

</details>

<details>
<summary>recycle-profile: PASS</summary>

````text
check: recycle
test_file: C:\Users\runneradmin\spacehawk-feas-recycle-2036-1798193169370641000\spacehawk-recycle-test-2036-1798193169370875200.txt
test_file_bytes: 48
elevated: yes
bin_listed: yes
bin_user_dirs: 3 (3 readable)
bin_index_files_before: 0
delete_elapsed_ms: 97
file_removed: yes
entry_search_ms: 0
recycle_entry_found: yes
index_path: C:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$I45M20Y.txt
data_path: C:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$R45M20Y.txt
recorded_size_bytes: 48
note: the recycled test file is left in the Recycle Bin as evidence
data_length_matches: yes
data_content_matches: yes
temp_dir_removed: yes
RESULT: PASS
````

</details>

<details>
<summary>recycle-profile-standard: PASS</summary>

````text
check: recycle
test_file: C:\Users\runneradmin\spacehawk-feas-recycle-2420-1798193169712722700\spacehawk-recycle-test-2420-1798193169713020900.txt
test_file_bytes: 48
elevated: no
bin_listed: yes
bin_user_dirs: 3 (3 readable)
bin_index_files_before: 1
delete_elapsed_ms: 94
file_removed: yes
entry_search_ms: 0
recycle_entry_found: yes
index_path: C:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$IKQWJGO.txt
data_path: C:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$RKQWJGO.txt
recorded_size_bytes: 48
note: the recycled test file is left in the Recycle Bin as evidence
data_length_matches: yes
data_content_matches: yes
temp_dir_removed: yes
RESULT: PASS
````

</details>

<details>
<summary>recycle-outdir: PASS</summary>

````text
check: recycle
test_file: D:\a\spacehawk\spacehawk\feasibility-out\spacehawk-feas-recycle-8900-1798193170118192500\spacehawk-recycle-test-8900-1798193170118307500.txt
test_file_bytes: 48
elevated: yes
bin_listed: yes
bin_user_dirs: 1 (1 readable)
bin_index_files_before: 0
delete_elapsed_ms: 67
file_removed: yes
entry_search_ms: 0
recycle_entry_found: yes
index_path: D:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$IS3XC1M.txt
data_path: D:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$RS3XC1M.txt
recorded_size_bytes: 48
note: the recycled test file is left in the Recycle Bin as evidence
data_length_matches: yes
data_content_matches: yes
temp_dir_removed: yes
RESULT: PASS
````

</details>

<details>
<summary>recycle-temp: HAZARD</summary>

````text
check: recycle
test_file: C:\Users\runneradmin\AppData\Local\Temp\spacehawk-feas-recycle-6756-1798193170231540500\spacehawk-recycle-test-6756-1798193170231809000.txt
test_file_bytes: 48
elevated: yes
bin_listed: yes
bin_user_dirs: 3 (3 readable)
bin_index_files_before: 2
delete_elapsed_ms: 71
file_removed: yes
entry_search_ms: 3020
recycle_entry_found: no
bin_index_files_after: 2
bin_index_files_parsed: 2
bin_newest_1: filetime 134426667697740000 C:\Users\runneradmin\spacehawk-feas-recycle-2420-1798193169712722700\spacehawk-recycle-test-2420-1798193169713020900.txt
bin_newest_2: filetime 134426667694310000 C:\Users\runneradmin\spacehawk-feas-recycle-2036-1798193169370641000\spacehawk-recycle-test-2036-1798193169370875200.txt
temp_dir_removed: yes
RESULT: FAIL deleted but not found in the Recycle Bin (possible permanent deletion)
````

</details>

<details>
<summary>recycle-temp-standard: HAZARD</summary>

````text
check: recycle
test_file: C:\Users\runneradmin\AppData\Local\Temp\spacehawk-feas-recycle-5548-1798193173551960000\spacehawk-recycle-test-5548-1798193173552348900.txt
test_file_bytes: 48
elevated: no
bin_listed: yes
bin_user_dirs: 3 (3 readable)
bin_index_files_before: 2
delete_elapsed_ms: 84
file_removed: yes
entry_search_ms: 3021
recycle_entry_found: no
bin_index_files_after: 2
bin_index_files_parsed: 2
bin_newest_1: filetime 134426667697740000 C:\Users\runneradmin\spacehawk-feas-recycle-2420-1798193169712722700\spacehawk-recycle-test-2420-1798193169713020900.txt
bin_newest_2: filetime 134426667694310000 C:\Users\runneradmin\spacehawk-feas-recycle-2036-1798193169370641000\spacehawk-recycle-test-2036-1798193169370875200.txt
temp_dir_removed: yes
RESULT: FAIL deleted but not found in the Recycle Bin (possible permanent deletion)
````

</details>

<details>
<summary>recycle-localappdata: HAZARD</summary>

````text
check: recycle
test_file: C:\Users\runneradmin\AppData\Local\spacehawk-feas-recycle-8540-1798193177002271600\spacehawk-recycle-test-8540-1798193177002502800.txt
test_file_bytes: 48
elevated: yes
bin_listed: yes
bin_user_dirs: 3 (3 readable)
bin_index_files_before: 2
delete_elapsed_ms: 74
file_removed: yes
entry_search_ms: 3024
recycle_entry_found: no
bin_index_files_after: 2
bin_index_files_parsed: 2
bin_newest_1: filetime 134426667697740000 C:\Users\runneradmin\spacehawk-feas-recycle-2420-1798193169712722700\spacehawk-recycle-test-2420-1798193169713020900.txt
bin_newest_2: filetime 134426667694310000 C:\Users\runneradmin\spacehawk-feas-recycle-2036-1798193169370641000\spacehawk-recycle-test-2036-1798193169370875200.txt
temp_dir_removed: yes
RESULT: FAIL deleted but not found in the Recycle Bin (possible permanent deletion)
````

</details>

<details>
<summary>recycle-roaming: HAZARD</summary>

````text
check: recycle
test_file: C:\Users\runneradmin\AppData\Roaming\spacehawk-feas-recycle-1480-1798193180245973200\spacehawk-recycle-test-1480-1798193180246195300.txt
test_file_bytes: 48
elevated: yes
bin_listed: yes
bin_user_dirs: 3 (3 readable)
bin_index_files_before: 2
delete_elapsed_ms: 76
file_removed: yes
entry_search_ms: 3024
recycle_entry_found: no
bin_index_files_after: 2
bin_index_files_parsed: 2
bin_newest_1: filetime 134426667697740000 C:\Users\runneradmin\spacehawk-feas-recycle-2420-1798193169712722700\spacehawk-recycle-test-2420-1798193169713020900.txt
bin_newest_2: filetime 134426667694310000 C:\Users\runneradmin\spacehawk-feas-recycle-2036-1798193169370641000\spacehawk-recycle-test-2036-1798193169370875200.txt
temp_dir_removed: yes
RESULT: FAIL deleted but not found in the Recycle Bin (possible permanent deletion)
````

</details>

<details>
<summary>virtual-list: PASS</summary>

````text
check: virtual_list
control: repeater
mode: auto
rows_total: 1000000
row_height: 32
key_calls: 1000000
rows_built: 111
rows_built_initial: 23
min_index_seen: 0
max_index_seen: 999999
ms_to_first_rows: 376
scroll_middle_reached: yes
scroll_middle_offset: 16000000
scroll_middle_extent_height: 32000000
scroll_end_reached: yes
scroll_end_offset: 31999420
scroll_end_extent_height: 32000000
scroll_api: ElementRef<ScrollView>::request_scroll_to
scroll_error: none
note_listview: ListView only takes an eager list of DataItem; ListBox, GridView and TreeView are eager too; only ItemsRepeater has a virtual source
note_keys: VirtualSource creates rows lazily but calls the key closure for every index at mount and whenever key_revision or len changes (O(n) time and memory), and compares all keys on every re-render of the owning component
note_focus: ItemsRepeater rows can be focusable controls (here Button) with automation names
note_selection: ItemsRepeater has no selection, no arrow-key navigation and no list semantics such as position in set; M2 would have to build them
note_scroll: programmatic scrolling needs ScrollView; ScrollViewer has no scroll request
RESULT: PASS
````

</details>

<details>
<summary>bitmap-4k: PASS</summary>

````text
check: feas_bitmap_4k
bitmap_width: 3840
bitmap_height: 2160
buffer_bytes: 33177600
ms_fill_buffer: 20.578
ms_create_bitmap: 11.851
draws: 121
frames_presented: 121
us_draw_avg: 108
us_draw_max: 11861
device_recreations: 0
canvas_width: 1028.0
canvas_height: 720.0
canvas_scale: 1.00
pointer_events: 5
pointer_first: 16.0,33.0
pointer_last: 136.0,33.0
pointer_last_bitmap_px: 508,99
pointer_last_cell: 3,0 (index 3)
note_renderer: hardware
note_bitmap_reuse: created 1 time(s) for 121 draw(s); kept across frames and resizes, uploaded again only for a new device
note_device_changed: DrawContext::device_changed is also true after a resize, so it does not by itself mean that the device was lost
note_pixel_format: create_bitmap takes tightly packed premultiplied BGRA
note_max_bitmap_size: windows-canvas has no query for it; only the size above was tried
note_scaling: draw_bitmap interpolates linearly, so 1 pixel lines fade when shrunk; render the treemap at canvas size times canvas_scale to get 1:1 pixels
note_draw_time: us_draw_* is CPU time inside the draw callback, without GPU work or present; the first frame includes the bitmap upload
note_pointer: positions are DIPs relative to the element, bitmap pixel = position / canvas size * bitmap size
RESULT: PASS
````

</details>

<details>
<summary>spacehawk-smoke: PASS</summary>

````text
(no report)
````

</details>
