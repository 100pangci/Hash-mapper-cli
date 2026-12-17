# Hash-Mapper-CLI

<a name="project-top"></a>

<p align="center"><img src=".github/readme-banner.svg" width="100%" alt="CLI / SHA-256 — Rename files by their hash"></p>

<p align="center"><a href="#guide-3">使用</a> &nbsp; · &nbsp; <a href="#guide-2">构建</a> &nbsp; · &nbsp; <a href="#guide-4">安全说明</a></p>

将指定目录中的文件重命名为其 **SHA-256 哈希前缀**（前缀长度可自定义，默认 16 位、保留原扩展名），并生成映射表，可随时查看、校验、一键还原原名。

## 功能特性

- 五个子命令：`rename` / `map` / `check` / `restore` / `clear`
- 哈希依据三种可选：`content`（仅文件内容）、`name`（仅原始文件名）、`both`（原名 + 内容，默认）
- SHA-256 由 **ring**（汇编/硬件指令优化）计算，**hex** 编码；哈希计算**并行**进行（rayon，一次性提出全部文件名后再批量并发算哈希，非逐个串行）；文件内容**流式分块**读取（1 MiB 缓冲），处理大文件不占额外内存
- 哈希前缀长度 1..=64 位可调，默认 16 位（碰撞概率约 1e-10）
- 保留原扩展名；同名哈希碰撞自动追加 `-2`、`-3` 后缀
- `--dry-run` 模拟预览；`--force` 允许在已有映射时重新生成（合并保留）
- `--exclude` 可排除文件或目录不改名（可重复指定）：支持裸文件名、通配符（`*` `?` `[...]`）、花括号展开（`'{1.txt,2.txt}'`，加引号防止 shell 先展开）与路径（绝对 / 相对当前目录 / 相对目标目录）；递归模式下排除目录时整个子树不处理
- `--recursive` 递归处理子目录（每个子目录各自维护映射表）
- 跳过隐藏文件、符号链接、子目录本身及映射文件，绝不覆盖已有文件
- **并发保护**：目录级锁文件（`.sha-map.lock`）防止两个实例同时操作同一目录互相覆盖映射
- **中断可恢复**：改名前先把完整计划落盘（pending 标记），中途断电/Ctrl-C 后下次任意命令自动续完或安全回退，原名永不丢失
- 全部命令与帮助均为中文

<a name="guide-2"></a>

## 构建

```bash
cargo build --release
# 二进制：target/release/hash-mapper
```

<a name="guide-3"></a>

## 使用

```bash
hash-mapper rename <目录> [选项]    # 重命名为哈希前缀并生成映射表
hash-mapper map <目录>              # 打印映射表
hash-mapper check <目录>            # 校验文件存在性与哈希一致性
hash-mapper restore <目录>          # 还原全部原始文件名
hash-mapper clear <目录>            # 删除映射表（不改动文件名）
hash-mapper --help                  # 查看帮助
hash-mapper rename --help           # 查看子命令选项
```

### rename 选项

| 选项 | 说明 |
|---|---|
| `-l, --length <N>` | 哈希前缀长度（1..=64），默认 16 |
| `-b, --basis <...>` | `content` / `name` / `both`，默认 `both`（`name` 时无需读文件内容，速度最快） |
| `--dry-run` | 只预览不实际改名、不写映射表 |
| `--force` | 目录已有映射时允许重新生成（合并并沿用原哈希依据与长度，同时清理失效/重复条目；显式传入的 `-b`/`-l` 与旧值不一致时会提示被忽略） |
| `--exclude <名称或路径>` | 排除文件/目录不改名（可多次指定）。支持文件名、通配符（`*.log`、`报告?.pdf`）、花括号 `'{1.txt,2.txt}'` 与路径（目录在 `-r` 时整树排除） |
| `-r, --recursive` | 递归处理所有子目录 |

### 示例

```bash
# 将图片目录全部重命名为 16 位哈希前缀（保留扩展名）
hash-mapper rename ./图片

# 用 8 位、仅按内容哈希，先预览
hash-mapper rename ./下载 --length 8 --basis content --dry-run

# 查看映射、校验、还原
hash-mapper map ./图片
hash-mapper check ./图片
hash-mapper restore ./图片

# 递归处理（含子目录）
hash-mapper rename . --recursive
hash-mapper restore . --recursive

# 递归时按路径排除：单个文件 / 整个子树
hash-mapper rename . --recursive --exclude ./相册/私密/1.jpg
hash-mapper rename . --recursive --exclude ./相册/私密

# 花括号与通配符（引号可防 shell 提前展开，不加引号 bash/zsh 也能识别）
hash-mapper rename . --recursive --exclude '{1.txt,2.txt}'
hash-mapper rename . --recursive --exclude '*.tmp' --exclude '日志/**/草稿*'
```

### 映射表

重命名后在目录下生成 `.sha-map.json`（随目录走，可迁移）：

```json
{
  "version": 1,
  "basis": "both",
  "length": 16,
  "entries": [
    { "new": "a1b2c3d4e5f60718.pdf", "original": "报告.pdf", "hash": "a1b2...（64 位完整哈希）" }
  ]
}
```

<a name="guide-4"></a>

## 安全说明

- 已有映射表时再次 `rename` 会被拒绝，需先 `restore` 或显式加 `--force`
- 映射表写入采用「临时文件 + fsync + 原子替换」，且改名前先落盘完整计划：任何时刻中断都不会损坏或丢失原名对应关系
- 同一目录同时只允许一个实例修改（锁文件），第二个实例会明确报错而不是静默覆盖
- 目标名发生冲突（前缀碰撞、内容重复或磁盘上已有同名文件）时自动追加 `-2`、`-3`…后缀，绝不覆盖任何文件
- 文件名不是有效 UTF-8 的文件会跳过并提示（避免映射表记录失真的原名导致无法还原）
- 内容相同的文件在 `content` 依据下会得到相同哈希名，第二个起自动加 `-2` 后缀（`both` 依据含文件名，同内容不同名不会碰撞）
- `restore` 还原前会**先校验内容哈希**：不符的文件默认跳过（防止被篡改的内容被当作原样还回去），确认无误可用 `--force` 跳过校验强制还原
- `restore` 会自动清理失去意义的冗余条目（文件已在原名 / 已消失 / 中断残留），全部收敛后映射表自动删除
- 映射表中指向目录之外的路径会被拦截并跳过（防篡改），绝不把文件搬出受管目录
- `check` 可检测文件是否被改动（哈希与映射不符以 ✗ 提示）；读取失败的文件单独计数，不与"内容不符"混淆
- 所有子命令的 `--recursive` 均递归任意深度的子目录

### 退出码

| 码 | 含义 |
|---|---|
| 0 | 完全成功 |
| 1 | 命令失败（目录不存在、映射表损坏、版本不支持、被锁拒绝等） |
| 3 | 部分完成（有改名失败 / 还原跳过 / 校验不符 / 子目录出错），详见输出 |

## 开发

```bash
cargo test      # 单元测试 + 端到端全流程测试
cargo clippy    # 代码检查
```

---

<p align="center"><a href="https://github.com/100pangci">100pangci</a> &nbsp; · &nbsp; <a href="#project-top">↑ Hash-mapper-cli</a></p>
