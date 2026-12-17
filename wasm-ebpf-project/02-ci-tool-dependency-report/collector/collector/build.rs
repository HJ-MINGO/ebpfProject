use anyhow::{Context as _, anyhow};
use aya_build::Toolchain;
fn main() -> anyhow::Result<()> {
    let cargo_metadata::Metadata { packages, .. } = cargo_metadata::MetadataCommand::new().no_deps().exec()?;
    let package = packages.into_iter().find(|p| p.name == "ci-collector-ebpf").ok_or_else(|| anyhow!("eBPF package not found"))?;
    let package = aya_build::Package { name: package.name.as_str(), root_dir: package.manifest_path.parent().context("missing eBPF directory")?.as_str(), ..Default::default() };
    aya_build::build_ebpf([package], Toolchain::default())
}
