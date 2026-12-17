use anyhow::{Context as _, bail};
use aya::{maps::{Array, PerCpuArray, RingBuf}, programs::TracePoint};
use ci_collector_common::{ExecEvent, FILENAME_LEN};
use std::collections::BTreeMap;
use wasmtime::{Config, Engine, Instance, Memory, Module, Store, TypedFunc};

const MAX_PATHS: usize = 1024;

fn target_cgroup_id() -> anyhow::Result<(u64, bool, Option<String>)> {
    let mut args = std::env::args();
    let program = args.next().unwrap_or_else(|| "ci-collector".into());
    let value = args.next().with_context(|| format!("usage: {program} <cgroup-id>"))?;
    let mut delay = false;
    let mut rule = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--test-delay" if !delay => delay = true,
            "--rule" if rule.is_none() => rule = Some(args.next().context("--rule requires a file path")?),
            _ => bail!("usage: {program} <cgroup-id> [--test-delay] [--rule PATH]"),
        }
    }
    let id: u64 = value.parse().context("cgroup-id must be a decimal integer")?;
    if id == 0 { bail!("cgroup-id must be nonzero"); }
    Ok((id, delay, rule))
}

struct WasmRule {
    store: Store<()>,
    memory: Memory,
    classify: TypedFunc<(i32, i32), i32>,
}

impl WasmRule {
    fn new(path: &str) -> anyhow::Result<Self> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config)?;
        let module = Module::from_file(&engine, path).context("failed to load Wasm rule file")?;
        let mut store = Store::new(&engine, ());
        store.set_fuel(10_000)?;
        let instance = Instance::new(&mut store, &module, &[])?;
        let memory = instance.get_memory(&mut store, "memory").context("rule must export memory")?;
        let classify = instance.get_typed_func::<(i32, i32), i32>(&mut store, "classify")?;
        Ok(Self { store, memory, classify })
    }

    fn classify(&mut self, filename: &[u8]) -> anyhow::Result<i32> {
        self.store.set_fuel(10_000)?;
        self.memory.write(&mut self.store, 1024, filename)?;
        Ok(self.classify.call(&mut self.store, (1024, filename.len() as i32))?)
    }
}

fn escaped(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|byte| std::ascii::escape_default(*byte)).map(char::from).collect()
}

fn print_event(bytes: &[u8], counts: &mut BTreeMap<Vec<u8>, u64>, omitted: &mut u64) {
    if bytes.len() != ExecEvent::BYTE_LEN { eprintln!("unexpected event size: {}", bytes.len()); return; }
    let pid = u32::from_ne_bytes(bytes[..4].try_into().expect("fixed layout"));
    let filename = &bytes[4..4 + FILENAME_LEN];
    let end = filename.iter().position(|byte| *byte == 0).unwrap_or(filename.len());
    let filename = &filename[..end];
    println!("pid={pid} filename={}", escaped(filename));
    if let Some(count) = counts.get_mut(filename) {
        *count = count.saturating_add(1);
    } else if counts.len() < MAX_PATHS {
        counts.insert(filename.to_vec(), 1);
    } else {
        *omitted = omitted.saturating_add(1);
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let (target, test_delay, rule_path) = target_cgroup_id()?;
    let mut rule = rule_path.as_deref().map(WasmRule::new).transpose().context("failed to initialize Wasm rule")?;
    let mut ebpf = aya::Ebpf::load(aya::include_bytes_aligned!(concat!(env!("OUT_DIR"), "/ci-collector-ebpf"))).context("failed to load eBPF object")?;
    let reserve_failures = ebpf.take_map("RESERVE_FAILURES").context("missing RESERVE_FAILURES")?;
    let reserve_failures = PerCpuArray::<_, u64>::try_from(reserve_failures).context("invalid RESERVE_FAILURES map")?;
    {
        let mut config = Array::<_, u64>::try_from(ebpf.map_mut("TARGET_CGROUP").context("missing TARGET_CGROUP")?)?;
        config.set(0, target, 0).context("failed to set target cgroup")?;
    }
    let program: &mut TracePoint = ebpf.program_mut("ci_exec_success").context("missing ci_exec_success")?.try_into()?;
    program.load().context("failed to load ci_exec_success")?;
    program.attach("sched", "sched_process_exec").context("failed to attach sched_process_exec")?;
    let ring_buf = RingBuf::try_from(ebpf.map_mut("EVENTS").context("missing EVENTS")?)?;
    // SAFETY: ebpf owns the map for the lifetime of the registered ring buffer.
    let mut ring_buf = unsafe { tokio::io::unix::AsyncFd::register(ring_buf) }
        .map_err(|error| anyhow::anyhow!("failed to register ring buffer: {error}"))?;
    println!("monitor attached for cgroup={target}; press Ctrl-C to stop");
    let mut counts = BTreeMap::new();
    let mut omitted = 0u64;
    let interrupted = if test_delay {
        println!("test: delaying ring buffer reads for 30 seconds");
        tokio::select! {
            signal = tokio::signal::ctrl_c() => { signal.context("failed to wait for Ctrl-C")?; true }
            _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => { println!("test: reading ring buffer now"); false }
        }
    } else { false };
    while !interrupted {
        tokio::select! {
            signal = tokio::signal::ctrl_c() => { signal.context("failed to wait for Ctrl-C")?; break; }
            ready = ring_buf.readable_mut() => {
                let mut ready = ready.context("ring buffer reader failed")?;
                while let Some(event) = ready.get_inner_mut().next() { print_event(&event, &mut counts, &mut omitted); }
                ready.clear_ready();
            }
        }
    }
    while let Some(event) = ring_buf.get_mut().next() {
        print_event(&event, &mut counts, &mut omitted);
    }
    println!("observed path counts:");
    for (filename, count) in &counts {
        println!("filename={} count={count}", escaped(filename));
    }
    if let Some(rule) = rule.as_mut() {
        for filename in counts.keys() {
            let classification = match rule.classify(filename) {
                Ok(1) => "source_control",
                Ok(2) => "checksum",
                Ok(3) => "multicall_tool",
                Ok(0) => "other",
                Ok(_) => "invalid_rule_result",
                Err(error) => { eprintln!("Wasm rule failed: {error}"); "rule_error" }
            };
            eprintln!("classification filename={} category={classification}", escaped(filename));
        }
    }
    println!("events omitted from counts due to path limit: {omitted}");
    let per_cpu = reserve_failures.get(&0, 0).context("failed to read ring buffer reserve failures")?;
    let total = per_cpu.iter().fold(0u64, |sum, value| sum.saturating_add(*value));
    println!("ring buffer reserve failures: {total}");
    println!("other kernel event loss is not measured");
    println!("monitor stopping");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::WasmRule;

    #[test]
    fn rule_classifies_full_paths() -> anyhow::Result<()> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/rules/classify.wat");
        let mut rule = WasmRule::new(path)?;
        assert_eq!(rule.classify(b"/usr/bin/git")?, 1);
        assert_eq!(rule.classify(b"/usr/bin/sha256sum")?, 2);
        assert_eq!(rule.classify(b"/bin/busybox")?, 3);
        assert_eq!(rule.classify(b"/usr/bin/id")?, 0);
        assert_eq!(rule.classify(b"/usr/bin/git-extra")?, 0);
        Ok(())
    }
}
