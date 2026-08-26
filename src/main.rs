use std::path::PathBuf;

use clap::{Parser, Subcommand};

mod hash;
mod map;
mod ops;

use hash::HashBasis;

// ---------------------------------------------------------------------------
// 帮助模板与文案
// ---------------------------------------------------------------------------

/// 根命令模板：中文化各节标题
const ROOT_TEMPLATE: &str = r#"{before-help}{about-with-newline}
用法：{usage}

命令：
{subcommands}

选项：
{options}{after-help}"#;

/// 叶子命令模板：中文化参数/选项标题
const LEAF_TEMPLATE: &str = r#"{before-help}{about-with-newline}
用法：{usage}

参数：
{positionals}

选项：
{options}{after-help}"#;

const ROOT_ABOUT: &str = "把目录里的文件重命名为 SHA-256 哈希前缀，并生成可一键还原的映射表";

const ROOT_LONG_ABOUT: &str = r#"
hash-mapper 把目录下的文件重命名为其 SHA-256 哈希的前缀（长度可自定义，默认 16 位），
保留原扩展名，并在目录中生成映射表 .sha-map.json 记录「原始名 ↔ 当前名 ↔ 完整哈希」，
随时可以查看、校验、一键还原。

安全特性：
  - 改名前先把完整计划落盘（事务保护），中断后下次命令自动恢复，原名永不丢失
  - 目标名冲突自动追加 -2、-3… 后缀，绝不覆盖任何文件
  - 目录级锁防止两个实例同时操作同一目录
  - 映射表中指向目录之外的路径会被拦截（防篡改）"#;

const ROOT_AFTER_HELP: &str = r#"示例：
  hash-mapper rename ./图片                       # 默认 16 位、依据 both
  hash-mapper rename ./下载 -l 8 -b content --dry-run   # 只预览不执行
  hash-mapper restore ./图片                      # 还原全部原始文件名
  hash-mapper rename . -r --exclude './相册/私密'   # 递归并整树排除子目录

提示：hash-mapper <命令> -h 查看该命令的完整说明与示例
退出码：0 成功　1 出错　3 部分完成"#;

const RENAME_AFTER_HELP: &str = r#"示例：
  hash-mapper rename ./图片                            # 默认：16 位，依据 both
  hash-mapper rename ./图片 -l 8                       # 8 位前缀
  hash-mapper rename ./下载 -b content --dry-run        # 仅内容哈希，先预览
  hash-mapper rename ./下载 -b name                    # 只按文件名，不读内容，最快
  hash-mapper rename . -r                              # 递归处理所有子目录
  hash-mapper rename . -r --exclude './相册/私密'         # 递归时整树排除子目录
  hash-mapper rename . -r --exclude '{1.txt,2.txt}'      # 花括号展开（引号防 shell 抢先展开）
  hash-mapper rename . -r --exclude '*.tmp' --exclude '报告?.pdf'   # 通配符
  hash-mapper rename ./图片 --force                    # 已有映射表时合并重建"#;

const RESTORE_AFTER_HELP: &str = r#"示例：
  hash-mapper restore ./图片           # 还原前逐个校验内容哈希，防还原被篡改的内容
  hash-mapper restore ./图片 --force   # 跳过校验强制还原（确认内容无误时使用）
  hash-mapper restore . -r             # 递归还原全部子目录

说明：
  - 会顺带清理失去意义的条目（文件已在原名 / 已消失 / 中断残留）
  - 全部收敛成功后映射表自动删除；有跳过项则保留并给出明细"#;

const CHECK_AFTER_HELP: &str = r#"输出说明：
  ✓ 通过          内容哈希与映射表一致
  ✗ 文件缺失       映射表里有记录但文件不存在
  ✗ 哈希不一致     文件存在但内容被改动过
  ✗ 读取失败       存在但读不了（权限等），单独计数不算作内容不符

示例：
  hash-mapper check ./图片
  hash-mapper check . -r"#;

const MAP_AFTER_HELP: &str = r#"示例：
  hash-mapper map ./图片
  hash-mapper map . -r"#;

const CLEAR_AFTER_HELP: &str = r#"警告：
  映射表删除后，文件的原始名称信息随之丢失，将无法再 restore 还原！
  如需保留对应关系，请先备份 .sha-map.json 或先执行 restore。

示例：
  hash-mapper clear ./图片
  hash-mapper clear . -r"#;

#[derive(Parser)]
#[command(
    name = "hash-mapper",
    version = "hash-mapper 0.1.0",
    disable_help_flag = true,
    disable_help_subcommand = true,
    disable_version_flag = true,
    help_template = ROOT_TEMPLATE,
    about = ROOT_ABOUT,
    long_about = ROOT_LONG_ABOUT,
    after_help = ROOT_AFTER_HELP
)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    /// 打印帮助（含示例与安全特性说明）
    #[arg(short = 'h', long = "help", action = clap::ArgAction::HelpLong)]
    help: (),

    /// 打印版本号
    #[arg(short = 'V', long, action = clap::ArgAction::Version)]
    version: (),
}

#[derive(Subcommand)]
enum Command {
    /// 重命名为哈希前缀并生成映射表
    Rename(RenameArgs),
    /// 依据映射表还原原始文件名（默认先校验内容）
    Restore(RestoreArgs),
    /// 校验文件存在性与哈希一致性
    Check(CheckArgs),
    /// 打印映射表
    Map(MapArgs),
    /// 删除映射表（不改动文件名，此后无法还原，慎用）
    Clear(ClearArgs),
}

#[derive(clap::Args)]
#[command(
    disable_help_flag = true,
    disable_version_flag = true,
    help_template = LEAF_TEMPLATE,
    next_line_help = true,
    about = "重命名为哈希前缀并生成映射表",
    long_about = "将目录中的文件重命名为「SHA-256 哈希前缀 + 原扩展名」，并生成映射表 .sha-map.json

工作方式：
  1. 收集候选文件（跳过隐藏文件、符号链接、已在映射表中的文件）
  2. 并行计算哈希（流式分块读取，大文件不占额外内存）
  3. 先把完整重命名计划落盘，再逐个执行 —— 中途中断后，
     下次任意命令都会自动恢复：已完成的提交、未执行的丢弃
  4. 目标名冲突自动追加 -2、-3… 后缀，绝不覆盖已有文件
  5. 已有映射表时默认拒绝；--force 可合并重建，同时清理失效与重复条目

哈希依据（-b）：
  content   仅按文件内容：相同内容的文件得到同名，第二个起加 -2 后缀
  name      仅按原始文件名：不读文件内容，速度最快
  both      文件名与内容结合（默认）

执行期间会在目标目录放置锁文件 .sha-map.lock，防止并发实例互相覆盖",
    after_help = RENAME_AFTER_HELP
)]
struct RenameArgs {
    /// 要处理的目录路径
    dir: PathBuf,

    /// 哈希前缀长度（十六进制字符数，取值 1..=64，默认 16）
    #[arg(short, long, value_parser = clap::value_parser!(u32).range(1..=64))]
    length: Option<u32>,

    /// 哈希依据：content / name / both（默认 both）
    #[arg(short, long)]
    basis: Option<String>,

    /// 模拟运行：只列出将要执行的重命名，不实际改名、不写映射表；
    /// 预览结果与实际执行完全一致
    #[arg(long)]
    dry_run: bool,

    /// 已有映射表时允许重新生成：合并保留现有映射，沿用其哈希依据与前缀长度，
    /// 同时清理失效（文件已消失）与重复条目
    #[arg(long)]
    force: bool,

    /// 排除指定文件或目录不改名（可重复指定）
    ///
    /// 支持四种写法：
    ///
    /// - 裸文件名（所有层级生效）：`1.txt`、`*.tmp`、`报告?.pdf`、`*.[mp][43]`
    ///
    /// - 花括号展开（shell 风格，支持嵌套）：`'{1.txt,2.txt}'`、`'pre{s1,s2}/{a,b}.txt'`
    ///
    /// - 相对路径：`./` 开头相对当前目录，其余相对目标目录（如 `sub/*.bak`）
    ///
    /// - 绝对路径：`/data/照片/私密`
    ///
    /// 含路径分隔符且指向目录时，递归模式下整个子树都不会被处理；
    /// 写法无效或磁盘上不存在时会给出警告
    #[arg(long = "exclude", action = clap::ArgAction::Append)]
    exclude: Vec<String>,

    /// 递归处理所有子目录（任意深度，每个子目录各自生成映射表）
    #[arg(short, long)]
    recursive: bool,

    /// 打印帮助（含工作方式与示例）
    #[arg(short = 'h', long = "help", action = clap::ArgAction::HelpLong)]
    help: (),
}

#[derive(clap::Args)]
#[command(
    disable_help_flag = true,
    disable_version_flag = true,
    help_template = LEAF_TEMPLATE,
    next_line_help = true,
    about = "依据映射表把文件名还原为原始名称",
    long_about = "依据映射表把文件名还原为原始名称。

还原前的安全措施：
  - 逐个核对内容哈希：不符的文件默认跳过，防止被篡改的内容被当作原样还回去
    （确认内容无误时可用 --force 跳过校验）
  - 自动清理失去意义的条目：文件已在原名、文件已消失、上次中断的残留计划
  - 全部收敛成功后映射表自动删除；有跳过项则保留并给出明细
  - 中断过的批量操作（pending 计划）会被识别并自动续完或安全回退",
    after_help = RESTORE_AFTER_HELP
)]
struct RestoreArgs {
    /// 要还原的目录路径
    dir: PathBuf,

    /// 跳过内容校验直接还原（默认会先核对哈希以保护被篡改的内容）
    #[arg(long)]
    force: bool,

    /// 递归还原所有子目录
    #[arg(short, long)]
    recursive: bool,

    /// 打印帮助
    #[arg(short = 'h', long = "help", action = clap::ArgAction::HelpLong)]
    help: (),
}

#[derive(clap::Args)]
#[command(
    disable_help_flag = true,
    disable_version_flag = true,
    help_template = LEAF_TEMPLATE,
    next_line_help = true,
    about = "校验映射表与实际文件的匹配情况（存在性 + 哈希一致性）",
    long_about = "校验映射表与实际文件的匹配情况。

对每一条映射记录：
  ✓ 通过        文件存在，内容哈希与映射一致
  ✗ 文件缺失     文件不存在
  ✗ 哈希不一致   文件存在但内容被改动过
  ✗ 读取失败     存在但无法读取（权限等），单独计数

上次中断遗留的计划条目会标注（计划未完成）并按实际存在的名字核对。",
    after_help = CHECK_AFTER_HELP
)]
struct CheckArgs {
    /// 要校验的目录路径
    dir: PathBuf,

    /// 递归校验所有子目录
    #[arg(short, long)]
    recursive: bool,

    /// 打印帮助
    #[arg(short = 'h', long = "help", action = clap::ArgAction::HelpLong)]
    help: (),
}

#[derive(clap::Args)]
#[command(
    disable_help_flag = true,
    disable_version_flag = true,
    help_template = LEAF_TEMPLATE,
    next_line_help = true,
    about = "打印映射表内容",
    long_about = "打印映射表内容，每行格式：当前哈希名 ← 原始文件名。

中断遗留的计划条目会标注（计划未完成）。",
    after_help = MAP_AFTER_HELP
)]
struct MapArgs {
    /// 要查看的目录路径
    dir: PathBuf,

    /// 递归查看所有子目录
    #[arg(short, long)]
    recursive: bool,

    /// 打印帮助
    #[arg(short = 'h', long = "help", action = clap::ArgAction::HelpLong)]
    help: (),
}

#[derive(clap::Args)]
#[command(
    disable_help_flag = true,
    disable_version_flag = true,
    help_template = LEAF_TEMPLATE,
    next_line_help = true,
    about = "删除映射表（不改动文件名，此后无法还原，慎用）",
    long_about = "删除目录中的映射表文件（不改动任何文件名）。

注意：映射表删除后，原始名称信息随之丢失，将无法再 restore 还原。
如需保留对应关系，请先备份 .sha-map.json 或先执行 restore。
同时会清理崩溃残留的临时文件 .sha-map.json.tmp。",
    after_help = CLEAR_AFTER_HELP
)]
struct ClearArgs {
    /// 要清理的目录路径
    dir: PathBuf,

    /// 递归清理所有子目录
    #[arg(short, long)]
    recursive: bool,

    /// 打印帮助
    #[arg(short = 'h', long = "help", action = clap::ArgAction::HelpLong)]
    help: (),
}

fn main() {
    let cli = Cli::parse();
    // 部分完成（有失败/跳过/不一致）时以退出码 3 结束；彻底失败为 1，成功为 0
    let mut partial = false;
    let outcome: Result<String, String> = match cli.command {
        Command::Rename(a) => {
            let basis = match HashBasis::parse(a.basis.as_deref().unwrap_or("both")) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("错误：{e}");
                    std::process::exit(1);
                }
            };
            let length = a.length.unwrap_or(16) as usize;
            let flags_explicit = a.basis.is_some() || a.length.is_some();
            let opts = ops::RenameOptions {
                basis,
                length,
                dry_run: a.dry_run,
                force: a.force,
                flags_explicit,
                exclude: &a.exclude,
            };
            ops::rename_dir(&a.dir, &opts, a.recursive).map(|r| {
                partial = r.failed > 0 || r.soft_errors > 0;
                format!(
                    "完成：重命名 {}，跳过 {}，失败 {}（前缀碰撞 {} 次）{}",
                    r.renamed,
                    r.skipped,
                    r.failed,
                    r.collisions,
                    if a.dry_run {
                        "（仅预览，未实际执行）"
                    } else {
                        ""
                    }
                )
            })
        }
        Command::Restore(a) => {
            let opts = ops::RestoreOptions {
                skip_verify: a.force,
            };
            ops::restore_dir(&a.dir, &opts, a.recursive).map(|r| {
                partial = r.skipped > 0 || r.failed > 0 || r.soft_errors > 0;
                format!(
                    "完成：还原 {}，清理冗余条目 {}，跳过 {}，失败 {}",
                    r.restored, r.cleaned, r.skipped, r.failed
                )
            })
        }
        Command::Check(a) => ops::check_dir(&a.dir, a.recursive).map(|r| {
            partial = r.missing > 0 || r.mismatch > 0 || r.unreadable > 0 || r.soft_errors > 0;
            format!(
                "完成：校验通过 {}，文件缺失 {}，哈希不符 {}，无法读取 {}",
                r.ok, r.missing, r.mismatch, r.unreadable
            )
        }),
        Command::Map(a) => ops::print_map(&a.dir, a.recursive).map(|soft| {
            partial = soft > 0;
            "映射表已打印".to_string()
        }),
        Command::Clear(a) => ops::clear_dir(&a.dir, a.recursive).map(|(n, soft)| {
            partial = soft > 0;
            format!("完成：已删除 {n} 个映射文件")
        }),
    };

    match outcome {
        Ok(msg) => {
            println!("{msg}");
            if partial {
                eprintln!("注意：存在未成功完成的条目，详见上方输出（退出码 3）");
                std::process::exit(3);
            }
        }
        Err(e) => {
            eprintln!("错误：{e}");
            std::process::exit(1);
        }
    }
}
