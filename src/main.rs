use std::path::PathBuf;

use clap::{Parser, Subcommand};

mod hash;
mod map;
mod ops;

use hash::HashBasis;

#[derive(Parser)]
#[command(
    name = "hash-mapper",
    version,
    about = "将指定目录中的文件重命名为 SHA-256 哈希前缀，并生成可还原的映射表",
    long_about = "hash-mapper 把目录下的文件重命名为其 SHA-256 哈希的前缀（可自定义长度，默认 16 位），\n保留原扩展名。重命名后会在目录中生成 .sha-map.json 映射表，记录\n「原始文件名 ↔ 当前文件名 ↔ 完整哈希」，随时可用 restore 子命令还原原名。\n\n常用命令：\n  hash-mapper rename ./图片        # 重命名目录下全部文件（默认 16 位、哈希依据 both）\n  hash-mapper map ./图片           # 查看映射表\n  hash-mapper check ./图片         # 校验文件与映射是否一致\n  hash-mapper restore ./图片       # 还原全部原始文件名"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 将目录中的文件重命名为哈希前缀，并生成映射表
    Rename(RenameArgs),
    /// 依据映射表把文件名还原为原始名称
    Restore(RestoreArgs),
    /// 校验映射表与实际文件的匹配情况（文件存在性 + 哈希一致性）
    Check(CheckArgs),
    /// 打印映射表
    Map(MapArgs),
    /// 删除目录中的映射表文件（不还原文件名）
    Clear(ClearArgs),
}

#[derive(clap::Args)]
struct RenameArgs {
    /// 要处理的目录路径
    dir: PathBuf,

    /// 哈希前缀长度（十六进制字符数，1..=64）
    #[arg(short, long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=64))]
    length: u32,

    /// 哈希依据：content=仅文件内容，name=仅原始文件名，both=文件名与内容结合
    #[arg(short, long, default_value = "both")]
    basis: String,

    /// 模拟运行：只列出将要执行的重命名，不实际改名、不写映射表
    #[arg(long)]
    dry_run: bool,

    /// 目录已有映射表时允许重新生成（会合并并保留现有映射，沿用其哈希依据与长度）
    #[arg(long)]
    force: bool,

    /// 排除指定文件名（可按文件名精确匹配，多个文件用多次 --exclude）
    #[arg(long = "exclude", action = clap::ArgAction::Append)]
    exclude: Vec<String>,

    /// 递归处理所有子目录（每个子目录各自生成映射表）
    #[arg(short, long)]
    recursive: bool,
}

#[derive(clap::Args)]
struct RestoreArgs {
    /// 要还原的目录路径
    dir: PathBuf,

    /// 递归还原所有子目录
    #[arg(short, long)]
    recursive: bool,
}

#[derive(clap::Args)]
struct CheckArgs {
    /// 要校验的目录路径
    dir: PathBuf,

    /// 递归校验所有子目录
    #[arg(short, long)]
    recursive: bool,
}

#[derive(clap::Args)]
struct MapArgs {
    /// 要查看的目录路径
    dir: PathBuf,

    /// 递归查看所有子目录
    #[arg(short, long)]
    recursive: bool,
}

#[derive(clap::Args)]
struct ClearArgs {
    /// 要清理的目录路径
    dir: PathBuf,

    /// 递归清理所有子目录
    #[arg(short, long)]
    recursive: bool,
}

fn main() {
    let cli = Cli::parse();
    let result: Result<String, String> = match cli.command {
        Command::Rename(a) => {
            let basis = match HashBasis::parse(&a.basis) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("错误：{e}");
                    std::process::exit(1);
                }
            };
            ops::rename_dir(&a.dir, basis, a.length as usize, a.dry_run, a.force, a.recursive, &a.exclude)
                .map(|r| {
                    format!(
                        "完成：重命名 {}，跳过 {}，失败 {}（前缀碰撞 {} 次）{}",
                        r.renamed,
                        r.skipped,
                        r.failed,
                        r.collisions,
                        if a.dry_run { "（仅预览，未实际执行）" } else { "" }
                    )
                })
        }
        Command::Restore(a) => ops::restore_dir(&a.dir, a.recursive)
            .map(|(r, s, f)| format!("完成：还原 {}，跳过 {}，失败 {}", r, s, f)),
        Command::Check(a) => ops::check_dir(&a.dir, a.recursive)
            .map(|(o, m, x)| format!("完成：校验通过 {}，文件缺失 {}，哈希不符 {}", o, m, x)),
        Command::Map(a) => ops::print_map(&a.dir, a.recursive).map(|_| "映射表已打印".to_string()),
        Command::Clear(a) => ops::clear_dir(&a.dir, a.recursive)
            .map(|n| format!("完成：已删除 {} 个映射文件", n)),
    };

    match result {
        Ok(msg) => println!("{msg}"),
        Err(e) => {
            eprintln!("错误：{e}");
            std::process::exit(1);
        }
    }
}