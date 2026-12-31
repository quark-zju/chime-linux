# 本 fork 的开发流程

## 分支

GitHub 只保留公开的 `main`。以 `origin/main` 为基线，按功能整理成少量提交，文档放在栈顶，方便跟进上游。公开历史可重写，文档保持简短。高频迭代在其他本地分支进行，保留开发历史，不推到 GitHub。更新公开分支前核对差异、测试和远端位置。

有时候，`main` 分支会堆积一些小修改，感觉类似 release branch 的 hotfix，这些小修改将在下一次 rebase 到 upstream/main 时清理。

重新整理 `main` 分支时，`git` 命令请携带 `SKIP_GIT_AGENT_MESSAGE=1`。

## 共享引擎

Core 同步给出首批候选，Rust Route A 在后台解码。Linux 用独立进程，Android 用应用内线程。新键取消旧请求，未完成的音节延迟 150 ms。显式选择以显示页为准，只有同一轮输入的神经刷新允许取回上一页。测试切换、超时和失焦时注意上屏的顺序和目标。

双拼按有效键对从左到右切分，只有分隔符前或末尾的落单声母可省略韵母。连续追加时，Core 从神经首选中保留与完整音节对齐、以汉字结尾的前缀。尾音未完成时多留一个完整音节重算。Stage 1 解码新增部分，临时首选只消费已识别的按键，不参与下一轮神经融合。回删或选词后检查前缀已失效。

`crates/cpu` 直接读取上游 Q4 / Q8 权重，Android 默认使用 Q4，Linux 默认使用 Q8。x86_64 按硬件选择 AVX-512 VNNI、AVX-VNNI 或浮点实现，ARM64 使用 SDOT 或浮点回退。整数路径用第二次点积补偿激活量化误差。更新模型时同时检查下载摘要、资源清单和固定参考分数。

连续追加按键时，Core 可沿用上次 Stage 2 刷新后显示的整句首选（至少两个字符），用 Stage 1 解码新增部分，拼成临时首选。音节未输完时可暂接原始按键。下一轮仍对整句解码，临时首选不参与神经请求、融合、防抖比较或学习。回删、分段选词或操作候选后停止沿用。Metal Tier 2 不更新前缀。

在仓库根目录使用 stable Rust。Linux 上全工作区默认会拉入 Apple 依赖，可分别运行以下检查。

```bash
cargo +nightly fmt --all --check
cargo +stable test --locked -p chime-neural --no-default-features --lib
cargo +stable test --locked -p chime-core --no-default-features --features neural-cpu --lib
cargo +stable test --locked -p chime-cpu --features linux-worker
```

## Linux 隔离测试

安装[构建依赖](../../linux/README.md)后执行以下命令。构建时校验资源、对照模型输出并运行隔离 Fcitx5 测试。不要修改正在使用的输入法配置。

```bash
work="${CHIME_BUILD_DIR:-$PWD/.build}/linux-test"
mkdir -p "$work"
assets=$(linux/resources.sh --model q8)
BUILD="$work/build"
STAGE="$work/stage"
python3 linux/package.py build --build-dir "$work/build" --assets "$assets"
python3 linux/package.py stage --build-dir "$work/build" --assets "$assets" --destdir "$work/stage"
linux/check-package.sh "$work/stage" "$work/build/addon/chime-fcitx5-test"
```

### 逐键回放

同一个服务进程，每句使用新用户目录。按实际键速调整 `--interval`（例如 40、80、120、200 ms）和末键到空格的 `--gaps`。区分神经候选就绪时间、空格等待和最终上屏文本。

```bash
printf '1\tmicrosoft\tandroid.replay\t\tjntmtmqivfbuco\t今天天气真不错\n2\tmicrosoft\tandroid.replay\t\tniiifjlemzyb\t你吃饭了没有\n3\tmicrosoft\tandroid.replay\t\twoyspythonxxjcbf\t我用 Python 写脚本\n' > "$BUILD/keys.tsv"
python3 linux/replay_cpu.py "$BUILD/core.so" "$STAGE/usr/share/chime" \
    "$STAGE/usr/lib/chime/chime-cpu" "$BUILD/keys.tsv" --scheme microsoft --interval 200 --gaps 100 100 100
```

## Android

[安装说明](../../android/README.md)列出工具链。以下步骤在 Linux 主机上构建本地调试包，不连接手机。

```bash
rustup +stable target add aarch64-linux-android
rustup +stable component add rust-src
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/26.1.10909125"
assets=$(linux/resources.sh --model q4)
export MODEL="$assets/neural"
export CHIME_MODEL=q4
cargo +stable test --locked -p chime-android
./android/apk.sh
./android/host-check.sh
```

`host-check.sh` 校验 APK 中的资源和许可，使用刚构建的 Kotlin JAR、Linux JNI 库和临时词库测试配置、同步与选词。它不执行 DEX 或界面。更新依赖、工具链或资源时复查 [APK 内的许可声明](../../android/notices/)。公开分发前核实模型、词表和 `core.imedict` 数据来源的再分发条款。

在已授权的 ARM64 设备上可用 `./android/jni.sh` 通过 adb 的 app_process 加载实际 APK，无需安装或切换输入法。多台设备时设置 `ANDROID_SERIAL`。安装后检查首次启用、深浅色主题、旧设置迁移、系统文件选择器、长按变体、展开选词及实体键盘。词库合并使用测试资料，避免导入个人数据。

### 模型对照

Android 打包默认使用 v0.30.0 的 Q4 权重，Linux 继续使用 v0.46.0 的 e8_l8 Q8 权重。首次运行 `linux/resources.sh --model q4` 下载校验，已有资源可直接设置 `MODEL`（并用 `CHIME_MODEL` 选择对应校验清单）。执行 `SDOT=residual ./android/check.sh` 将探针推送到临时目录，对照固定 FP32 参考分数与候选顺序，并检查增量 KV、批处理与取消。退出时清理临时目录，无需安装或切换键盘。

APK 采用 SDOT 余量补偿。设备不支持 dotprod 时回退到 FP32。单独运行检查脚本时省略 `SDOT` 可测试通用路径，`SDOT=1` 测试无补偿路径。

### 微软双拼逐键回放

```sh
SDOT=residual REPLAY_MS=200 REPEATS=3 ./android/check.sh
```

设备端按间隔发出按键，新键取消过时搜索，已经算完的分支可继续使用。每句分别运行关闭和开启 token 缓存的版本，两者都保留前文缓存。脚本校验最终全部候选 JSON 完全一致。`last` 表示末键复用行数 / 新请求计算行数，复用包括同批去重。`final` 从末键发出计至 Route A 返回，不含 Stage 1、界面和上屏。

缓存键包含前文和完整 token 序列。每条只保留末步 KV 和隐藏状态，命中后按当前允许的 token 重新打分。默认 LRU 上限 256 条，张量约 25 MiB。切换输入会话时调用 `Backend::clear`，或销毁后端。

### Core 无界面测试

使用上面的环境变量运行 `./android/ime.sh`，要求 `MODEL` 的上一级目录包含 `core.imedict`。脚本只在设备临时目录创建测试配置和 SQLite 数据库，退出时清理。每句新建进程，共享测试配置，检查前一进程保存的学习记录数。

`ime` 示例在主线程调用 Core，后台线程复用原生模型和 token 缓存。输入新键会取消旧请求，未完整的拼音延迟 150 ms 发起搜索。默认模拟微软双拼每键 200 ms，末键后立即按空格，最多等神经结果 500 ms。最后一项改用每键 40 ms，人为延迟末次请求以检查超时提交。这里只检查 Core 返回的文本，不涉及 Android 编辑器。

### 分阶段计时

`CHIME_TRACE=1 STAGE1_BENCH=1 ./android/ime.sh` 会额外打印每键同步解码、请求准备、后台推理与缓存、融合耗时。独立的 Stage 1 测试连续跑六遍四句共 38 键，不加按键间隔，不启用神经线程。首遍用于预热，末遍输出各键候选页的 JSON 摘要供版本间对照。
