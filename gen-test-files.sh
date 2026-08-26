#!/usr/bin/env bash
# gen-test-files.sh —— 在指定文件夹生成 1000+ 个测试文件，供手动测试 Hash-Mapper
#
# 用法:
#   ./gen-test-files.sh [目录] [数量]
#   ./gen-test-files.sh ./test-files 1000   # 默认即此
#
# 生成的文件特意覆盖各种边界情况：
#   - 中文文件名、含空格文件名、超长文件名、无扩展名
#   - 多种扩展名 (txt/pdf/jpg/mp3/docx/png/zip/mp4/log/csv...)
#   - 空文件（每 50 个一个）
#   - 内容完全相同的重复文件（每 37 个一对；用 --basis content 时可触发哈希碰撞的 -2 后缀）
#   - 大小不一的内容（几字节到几 KB）
# 另外附加边界用例（默认不参与 rename，可验证工具会正确跳过）：
#   - 隐藏文件 .hidden.txt
#   - 子目录 subdir/ 及其中的文件
#
set -euo pipefail

DIR="${1:-./test-files}"
COUNT="${2:-1000}"

if [[ "$COUNT" -lt 1 ]]; then
    echo "错误：数量必须 >= 1" >&2
    exit 1
fi

mkdir -p "$DIR"

EXTS=(txt pdf jpg png mp3 mp4 docx zip log csv md json html)
CN_PARTS=(报告 笔记 照片 文档 备份 记录 草稿 资料 清单 方案)
EN_WORDS=(report note photo document backup record draft material list plan)

echo "==> 正在向 $DIR 生成 $COUNT 个测试文件 ..."

for ((i = 1; i <= COUNT; i++)); do
    ext="${EXTS[$((i % ${#EXTS[@]}))]}"

    # 命名风格轮换：纯中文 / 英文 / 含空格 / 无扩展名 / 超长名 / 中英混合
    case $((i % 6)) in
        0) name="${CN_PARTS[$((i % 10))]}_${i}.${ext}" ;;                          # 中文名
        1) name="${EN_WORDS[$((i % 10))]}-${i}.${ext}" ;;                          # 英文名
        2) name="文件 ${i} 号.${ext}" ;;                                            # 含空格
        3) name="noext_${i}" ;;                                                    # 无扩展名
        4)                                                                         # 超长名（约 190 字符）
            pad=$(printf 'a%.0s' $(seq 1 180))
            name=$(printf 'long_%06d_%s.%s' "$i" "$pad" "$ext")
            ;;
        5) name="${CN_PARTS[$((i % 10))]}${EN_WORDS[$((i % 10))]}_${i}.${ext}" ;;  # 中英混合
    esac

    file="$DIR/$name"

    if (( i % 50 == 0 )); then
        : > "$file"                                   # 空文件
    elif (( i % 37 == 0 )); then
        cat "$prev" > "$file"                         # 与上一个文件内容相同 → 测 -2 后缀
    else
        size=$(( (RANDOM % 4096) + i ))               # 几字节 ~ 4KB 的随机内容
        head -c "$size" /dev/urandom > "$file"
    fi

    prev="$file"

    (( i % 200 == 0 )) && echo "    已生成 $i / $COUNT"
done

# ---- 边界用例：验证工具会跳过隐藏文件与子目录 ----
: > "$DIR/.hidden.txt" && printf 'hidden file\n' > "$DIR/.hidden.txt"
mkdir -p "$DIR/subdir"
printf 'inside subdir\n' > "$DIR/subdir/inner.txt"
printf 'nested deeper\n' > "$DIR/subdir/nested.txt"

total=$(find "$DIR" -type f ! -path "$DIR/subdir/*" ! -name '.*' | wc -l)
echo "==> 完成！共生成 $total 个顶层文件（另有 subdir/ 内 2 个、隐藏文件 1 个）"
echo
echo "接下来可手动测试，例如："
echo "  cargo build --release"
echo "  ./target/release/hash-mapper rename $DIR --dry-run             # 先预览（默认 both 依据）"
echo "  ./target/release/hash-mapper rename $DIR --basis content --dry-run   # content 依据可看到同内容文件的 -2 后缀"
echo "  ./target/release/hash-mapper rename $DIR                       # 实际改名"
echo "  ./target/release/hash-mapper map $DIR                          # 查看映射"
echo "  ./target/release/hash-mapper check $DIR                        # 校验"
echo "  ./target/release/hash-mapper restore $DIR                      # 还原原名"
