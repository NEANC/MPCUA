# MaaAshArms 临时更新器

在 [MaaAshArms](https://github.com/melancholyFishAndWater/MaaAshArms) 内置更新不可用时，使用本分支的 `MaaAshArmsUpdater.exe` 更新 **Windows x64 桌面整包**。更新包含 MXU、MaaFramework、Python 运行时和任务资源。运行更新器无需安装 Rust 或 Python。

## 使用

1. 结束任务并退出 MaaAshArms。把 `MaaAshArmsUpdater.exe` 放到 `MaaAshArms.exe` 和 `interface.json` 所在目录。
2. 双击更新器。需要 MirrorChyan 加速时，选 `5` → `1` 输入或粘贴 CDK。每个字符显示为 `*`，按回车后显示接收的字符数，并自动查询一次 CDK 状态和有效期。留空回车取消。按 `0` 返回。没有 CDK 可跳过这一步。
3. 选 `1` 检查更新，核对目标版本后选 `1` 下载并安装。在提示时确认。看到“更新完成”后再启动客户端。

默认使用 Beta 频道，可获取内测版和正式版。按 [上游更新说明](https://github.com/melancholyFishAndWater/MaaAshArms/blob/main/docs/zh_cn/manual/updates.md)，`resource/`、`agent/` 和 `interface.json` 会整体替换，**这两处目录内的自定义文件也会移除**。请先另存手工改动。`config/`、`debug/`、`logs/` 和本更新器会保留。

更新前，程序检查 SHA-256、ZIP、项目名称、版本、入口和 x64 运行环境，再备份即将改动的文件。首次安装保留任务目录之外的新包未含文件。以后仅清理清单内未被修改的过期文件。中断后请保留 `.maa-updater/` 并重新启动更新器。需要撤销时选 `3` → `1` 离线回滚并保留当前配置。每次只保留上一次操作前的备份。

## 更新源

本项目的 [镜像发布流程](https://github.com/melancholyFishAndWater/MaaAshArms/blob/main/.github/workflows/mirrorchyan_release.yml) 使用 `MaaAshArms` 多平台资源。更新器请求 `windows/amd64`。自动模式先用空 CDK 查询版本，镜像检测失败时通过 [GitHub Releases](https://github.com/melancholyFishAndWater/MaaAshArms/releases) 查版本。确认下载后，更新器用单连接下载镜像整包。没有 CDK 或授权失败时，自动模式只尝试同标签的 GitHub 包。完整性校验失败即停止。

CDK 仅在本次进程有效。脚本可用进程环境变量 `MAAASHARMS_MIRRORCHYAN_CDK` 传入。不要将其放入命令参数或配置文件。**输入后自动查询、手动查询和申请下载链接都可能消耗当日下载额度。** 返回菜单不会重复查询。查询失败后，可在 MirrorChyan 管理页选 `1` 更换 CDK 或选 `2` 重试。错误码见 [MirrorChyan 文档](https://github.com/MirrorChyan/docs/blob/main/ErrorCode.md)。

## 命令行

```powershell
.\MaaAshArmsUpdater.exe info
.\MaaAshArmsUpdater.exe --project "D:\Games\MaaAshArms" check --json
.\MaaAshArmsUpdater.exe update --yes
.\MaaAshArmsUpdater.exe update --source mirrorchyan --yes
.\MaaAshArmsUpdater.exe update --source github --threads 8 --yes
.\MaaAshArmsUpdater.exe rollback --yes
```

`check` 有更新时返回 `10`，无需更新时返回 `0`。脚本中 `--yes` 会跳过确认。`--source mirrorchyan` 只使用镜像，下载需要 CDK。`update --tag` 使用 GitHub 指定版本，允许降级，旧版可能无法读取新版配置。更多参数见 `--help`。

## 本地构建

使用 Windows x64 的稳定版 Rust 和对应的链接工具。构建产物为 `target/release/MaaAshArmsUpdater.exe`。

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

本项目采用 [MIT 许可证](./LICENSE)。
