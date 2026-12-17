#![no_std]
#![no_main]
use aya_ebpf::{EbpfContext, helpers::{bpf_get_current_cgroup_id, bpf_probe_read_kernel_str_bytes}, macros::{map, tracepoint}, maps::{Array, PerCpuArray, RingBuf}, programs::TracePointContext};
use ci_collector_common::{ExecEvent, FILENAME_LEN};

#[map]
static TARGET_CGROUP: Array<u64> = Array::with_max_entries(1, 0);
#[map]
static EVENTS: RingBuf = RingBuf::with_byte_size(256 * 1024, 0);
// CPU별 독립 카운터의 인덱스 0: ring buffer 예약 실패.
#[map]
static RESERVE_FAILURES: PerCpuArray<u64> = PerCpuArray::with_max_entries(1, 0);

#[tracepoint]
pub fn ci_exec_success(ctx: TracePointContext) -> u32 {
    let _ = record_success(ctx);
    0
}

fn record_success(ctx: TracePointContext) -> Result<(), i32> {
    let target = TARGET_CGROUP.get(0).ok_or(-1)?;
    if *target == 0 || *target != unsafe { bpf_get_current_cgroup_id() } { return Ok(()); }
    // VM tracepoint format: __data_loc filename at offset 8.
    let location: u32 = unsafe { ctx.read_at(8)? };
    let offset = (location & 0xffff) as usize;
    let length = (location >> 16) as usize;
    if offset == 0 || length == 0 || length > FILENAME_LEN { return Ok(()); }
    let mut entry = match EVENTS.reserve::<ExecEvent>(0) {
        Some(entry) => entry,
        None => {
            if let Some(value) = RESERVE_FAILURES.get_ptr_mut(0) {
                // CPU별 슬롯이지만 같은 CPU에서 중첩 실행되면 증가가 누락될 수 있다.
                unsafe { *value = (*value).wrapping_add(1); }
            }
            return Ok(());
        }
    };
    let mut event = ExecEvent { pid: ctx.tgid(), filename: [0; FILENAME_LEN] };
    let filename = unsafe { (ctx.as_ptr() as *const u8).add(offset) };
    if unsafe { bpf_probe_read_kernel_str_bytes(filename, &mut event.filename) }.is_err() {
        entry.discard(0);
        return Ok(());
    }
    entry.write(event);
    entry.submit(0);
    Ok(())
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! { loop {} }
#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 13] = *b"Dual MIT/GPL\0";
