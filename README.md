# Hash-Mapper-CLI

将指定目录中的文件重命名为其 **SHA-256 哈希前缀**（前缀长度可自定义，默认 16 位、保留原扩展名），并生成映射表，可随时查看、校验、一键还原原名。

## 功能特性

- 五个子命令：`rename` / `map` / `check` / `restore` / `clear`
- 哈希依据三种可选：`content`（仅文件内容）、`name`（仅原始文件名）、`both`（原名 + 内容，默认）
- SHA-256 由 **ring**（汇编/硬件指令优化）计算，**hex** 编码；哈希计算**并行**进行（rayon，一次性提出全部文件名后再批量并发算哈希，非逐个串行）
- 哈希前缀长度 1..=64 位可调，默认 16 位（碰撞概率约 1e-10）
- 保留原扩展名；同名哈希碰撞自动追加 `-2`、`-3` 后缀
- `--dry-run` 模拟预览；`--force` 允许在已有映射时重新生成（合并保留）
- `--exclude <文件名>` 可排除指定文件不改名（可重复指定）
- `--recursive` 递归处理子目录（每个子目录各自维护映射表）
- 跳过隐藏文件、符号链接、子目录本身及映射文件，绝不覆盖已有文件
- 全部命令与帮助均为中文

## 构建

```bash
cargo build --release
# 二进制：target/release/hash-mapper
```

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
| `--force` | 目录已有映射时允许重新生成（合并并沿用原哈希依据与长度） |
| `--exclude <文件名>` | 排除该文件不改名（可多次指定） |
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

## 安全说明

- 已有映射表时再次 `rename` 会被拒绝，需先 `restore` 或显式加 `--force`
- 目标文件名已被磁盘上其他文件占用时，跳过并提示，绝不覆盖
- 内容相同的文件（`content`/`both` 依据）会得到相同哈希名，第二个起自动加 `-2` 后缀
- `restore` 时若原文件被手动改名/删除或原名被占用，会跳过并在完成后提示
- `check` 可检测文件是否被改动（哈希与映射不符会标红提示）

## 开发

```bash
cargo test      # 单元测试 + 端到端全流程测试
cargo clippy    # 代码检查
```