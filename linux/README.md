# 在 Linux 上使用 Chime

支持 x86_64 Linux 和 Fcitx5。以下命令在仓库根目录执行。首次构建需要联网下载上游词典和键盘模型，资源缓存在仓库的 `.bench/assets/`，与 Android 共用，每次复用前校验 SHA-256。安装后可离线使用，资源随本地包安装，不随源码分发。请遵守[上游许可](../LICENSE)及资源附带的 NOTICE。

## 安装（Arch Linux）

准备好 base-devel、CMake、pkgconf、Fcitx5、json-c、Python 3、curl、flock、unzip 和 rustup 的 stable 工具链。用普通用户构建。

```bash
work=$(mktemp -d "$HOME/chime-build.XXXXXXXX")
assets=$(linux/resources.sh)
(
    cd linux/arch
    CHIME_ASSET_DIR="$assets" BUILDDIR="$work/build" PKGDEST="$work" makepkg
)
sudo pacman -U "$work"/chime-fcitx5-*.pkg.tar.zst
```

重启 Fcitx5，在配置工具中添加 **Chime**。默认使用全拼。双拼用户可在首次启用前创建 `$XDG_DATA_HOME/chime/config.toml`（默认在 `~/.local/share/chime/`），写入以下设置。已有配置请编辑对应项。

```toml
scheme = "microsoft" # 也可用 xiaohe、ziranma 或 full
```

修改后重启 Fcitx5。学习数据和配置在同一目录。卸载时先从输入法列表移除 Chime，再运行 `sudo pacman -R chime-fcitx5`，重启 Fcitx5。用户数据会保留。

其他发行版可参考[隔离构建和暂存步骤](../docs/agents/workflows.md#linux-隔离测试)。

【可选步骤】如果希望由 systemd 管理推理服务，运行 `systemctl --user enable --now chime-cpu.socket`，然后重启 Fcitx5。服务退出后，插件重新连接时会自动启动新进程。升级后执行 `systemctl --user daemon-reload`，卸载前执行 `systemctl --user disable --now chime-cpu.socket`。

## 与上游 macOS 版区别

### Shift 切换

用 Fcitx5 的备用切换键（默认左 Shift）切到英文时，默认先提交中文。无候选时保留原始按键。若偏好提交原始拼写，启动 Fcitx5 前设置 `CHIME_SHIFT_COMMIT=raw`。已按下的空格仍优先选词。

### 选词与等待

连续输入时，首选会尽量保留已识别的部分（如「使用 Linux」），减少闪烁。新的神经候选就绪后，整句仍可调整。

数字键或鼠标点选会直接提交所选候选。空格、触发上屏的标点和默认的 Shift 切换会给后台神经候选最多 500 ms。超时或提前输入下一键时使用当前候选。可设置 `CHIME_COMMIT_WAIT_MS`（0–500）缩短等待。

切换窗口前请确认文字已经上屏。失焦时会取消等待，避免把内容写到其他窗口。
