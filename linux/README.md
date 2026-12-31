# 在 Linux 上使用 Chime

支持 x86_64 Linux 和 Fcitx5。以下命令在仓库根目录执行。首次构建需要联网下载上游词典和键盘模型。请遵守[上游许可](../LICENSE)及资源附带的 NOTICE。构建产物默认放在仓库内已忽略的 `.build/` 目录，删除即可清理。

## 安装（Arch Linux）

准备好 base-devel、CMake、pkgconf、Fcitx5、json-c、Python 3、curl、flock、unzip 和 rustup 的 stable 工具链。用普通用户构建。

```bash
build_dir=${CHIME_BUILD_DIR:-"$PWD/.build"}
work="$build_dir/linux"
mkdir -p "$work"
work=$(realpath "$work")
assets=$(linux/resources.sh --model q8)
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
