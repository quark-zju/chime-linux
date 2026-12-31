# 在 Android 上使用 Chime

支持 Android 8 及以上的 ARM64 设备。模型和词典随 APK 安装，离线运行。仅供个人使用，请勿分发包含资源的调试包。

## 安装

在 Linux x86_64 上准备 Rust stable（rustup）、JDK 21、Android SDK 35、Build Tools 36.0.0、NDK 26.1.10909125、adb、Python 3、curl、flock、zip 和 unzip。设置 `ANDROID_HOME`。默认使用 Android Studio 附带的 Kotlin 编译器，也可设置 `KOTLIN_HOME` 指向 Kotlin 2.1。

连接已授权 USB 调试的手机，在仓库根目录执行以下命令。脚本会构建并安装 APK。

```bash
./android/install.sh
```

打开 **Chime**，在「启用」页按提示启用并选择「Chime 拼音」。默认微软双拼，在试打区输入 `nihk` 即可看到「你好」。

「设置」可改用全拼、小鹤双拼或自然码，调整按键振动、排版、标点、表情联想和模糊音。个人词库可导出为 `.chimesync` 文件或从文件合并。文件包含个人学习记录，请妥善保管。隐私说明、组件来源和许可可在「关于」中离线查看。

升级时保留 `.build/android/debug.p12` 并重新运行脚本。卸载应用会删除设置和学习记录。
