mod archive;
mod clocks;
mod import;

use anyhow::{bail, ensure, Context, Result};
use clap::{Parser, Subcommand};
use family_core::{storage, Manifest, Source};
use serde_json::json;
use std::{
    fs,
    io::{self, BufReader, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(version, about = "家庭空间 · 离线迁移与校验")]
struct Cli {
    #[arg(long, global = true, env = "FAMILY_ROOT")]
    root: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// 从只读媒体目录生成临时来源清单，不推断评论
    Scan {
        #[arg(long)]
        source: String,
        #[arg(long)]
        instance: String,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// 配合亲宝宝本地记录与评论资料生成清单
    Prepare {
        #[arg(long)]
        instance: String,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        metadata: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// 校验完整快照与源文件，不修改目标数据库
    Check {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
    },
    /// 复制原件和写入来源集合，初始仅管理员在本机 CLI 能读
    Import {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
    },
    /// 列出本机集合及状态
    List,
    /// 逐件回读媒体并核对结构、分母与缺口
    Audit {
        #[arg(long)]
        collection: String,
        #[arg(long)]
        gaps: Option<PathBuf>,
    },
    /// 核对后将整个集合发布给所有者，成员仍需本机 grant
    Publish {
        #[arg(long)]
        collection: String,
        #[arg(long)]
        accept_incomplete: bool,
    },
    /// 隔离集合并清除集合级授权，保留原数据
    Unpublish {
        #[arg(long)]
        collection: String,
    },
    /// 从同一读取快照导出可独立校验的原件和讨论
    Export {
        #[arg(long)]
        collection: String,
        #[arg(long)]
        out: PathBuf,
    },
}

fn save_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let parent = path
        .parent()
        .filter(|x| !x.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(file.as_file_mut(), value)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .map_err(|e| e.error)
        .context("无法写入新清单，输出文件必须不存在")?;
    storage::sync_dir(parent)
}

fn load(path: &Path) -> Result<Manifest> {
    let file = fs::File::open(path)?;
    ensure!(file.metadata()?.is_file(), "清单必须为普通文件");
    let data: Manifest = serde_json::from_reader(BufReader::new(file)).map_err(|e| {
        anyhow::anyhow!(
            "无法解析清单，请核对格式及 UTF-8，行 {} 列 {}",
            e.line(),
            e.column()
        )
    })?;
    ensure!(
        data.version == 1 && !data.sources.is_empty(),
        "需要 version=1 和非空 sources"
    );
    let mut seen = std::collections::HashSet::new();
    for s in &data.sources {
        ensure!(seen.insert((&s.source, &s.instance)), "重复的来源实例");
    }
    Ok(data)
}

fn plan(
    input: &Path,
    source: &str,
    instance: &str,
    metadata: Option<&Path>,
    out: &Path,
) -> Result<()> {
    ensure!(
        !instance.trim().is_empty() && matches!(source, "qbb" | "zspace"),
        "来源仅支持 qbb 或 zspace，需要指定匿名实例代号"
    );
    let input = input.canonicalize()?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(!parent.starts_with(&input), "请将清单另存到扫描目录之外");
    let mut m = family_qbb::prepare(&input, instance, metadata)?;
    ensure!(m.sources.len() == 1, "需要单个来源");
    if source == "zspace" {
        let s = &mut m.sources[0];
        s.source = "zspace".into();
        for a in &mut s.assets {
            a.day_hint = None;
        }
    }
    for asset in &mut m.sources[0].assets {
        clocks::enrich(&input, asset)?;
    }
    save_json(out, &m)?;
    for s in &m.sources {
        report(s);
    }
    Ok(())
}

fn report(s: &Source) {
    println!(
        "{}",
        json!({"source":s.source,"assets":s.assets.len(),"records":s.records.len(),"comments":s.comments.len(),"gaps":s.gaps.len(),"skipped":s.skipped,"expected":s.expected})
    );
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = || {
        cli.root
            .as_deref()
            .context("请用 --root 指定已初始化的存储目录")
    };
    match cli.action {
        Action::Scan {
            input,
            source,
            instance,
            out,
        } => plan(&input, &source, &instance, None, &out)?,
        Action::Prepare {
            input,
            metadata,
            instance,
            out,
        } => plan(&input, "qbb", &instance, Some(&metadata), &out)?,
        Action::Check { input, manifest } => {
            let data = load(&manifest)?;
            let scratch = tempfile::tempdir()?;
            family_core::init(scratch.path())?;
            for s in &data.sources {
                let result = import::run(scratch.path(), &input.canonicalize()?, s, true)?;
                println!("{result}");
            }
        }
        Action::Import { input, manifest } => {
            let root = root()?.canonicalize()?;
            let input = input.canonicalize()?;
            for dir in [root.join("media"), root.join("state")] {
                if input.starts_with(&dir) || dir.starts_with(&input) {
                    bail!("只读来源必须与应用数据卷隔离")
                }
            }
            for s in &load(&manifest)?.sources {
                println!("{}", import::run(&root, &input, s, false)?);
                io::stdout().flush()?;
            }
        }
        Action::List => archive::list(root()?)?,
        Action::Audit { collection, gaps } => {
            let r = archive::audit(root()?, &collection, gaps.as_deref())?;
            println!("{r}");
            ensure!(r["storage_ok"] == true, "存在缺件或完整性错误");
        }
        Action::Export { collection, out } => archive::export(root()?, &collection, &out)?,
        Action::Publish {
            collection,
            accept_incomplete,
        } => archive::access(root()?, &collection, true, accept_incomplete)?,
        Action::Unpublish { collection } => archive::access(root()?, &collection, false, false)?,
    }
    Ok(())
}
