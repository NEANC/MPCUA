# MaaAshArms 临时更新器

在 [MaaAshArms](https://github.com/melancholyFishAndWater/MaaAshArms) 内置更新不可用时，使用本分支的 `MaaAshArmsUpdater.exe` 更新 **Windows x64 桌面整包**。更新包含 MXU、MaaFramework、Python 运行时和任务资源。运行更新器无需安装 Rust 或 Python。

## 使用

1. 结束任务并退出 MaaAshArms。把 `MaaAshArmsUpdater.exe` 放到 `MaaAshArms.exe` 和 `interface.json` 所在目录。首次使用请先从 [GitHub Releases](https://github.com/melancholyFishAndWater/MaaAshArms/releases) 下载并解压 Windows x86_64 整包。空目录无法直接安装。
2. 双击更新器。需要 GitHub 代理时按 `4` 输入地址。需要 MirrorChyan 加速时按 `5` 输入或粘贴 CDK。两项都可跳过。
3. 按 `1` 检查更新，核对目标版本后按 `1` 下载并安装。在提示时确认。看到“更新完成”后再启动客户端。

主菜单直接显示常用设置。按 `6` 切换来源，`7` 切换频道，`8` 调整 GitHub 下载线程，`9` 查看项目信息。`R` 只重置常用设置，清除 CDK 请按 `X`。

菜单修改的 GitHub 代理、来源、频道和线程数会自动保存到客户端目录下的 `.maa-updater/settings.json`，下次打开菜单时恢复。更新和回滚不会覆盖它。CDK 和有效期不写入此文件。命令行子命令独立使用参数和默认值，不读写菜单设置或已保存的 CDK。

默认使用 Beta 频道，可获取内测版和正式版。按 [上游更新说明](https://github.com/melancholyFishAndWater/MaaAshArms/blob/main/docs/zh_cn/manual/updates.md)，`resource/`、`agent/` 和 `interface.json` 会整体替换，**这两处目录内的自定义文件也会移除**。请先另存手工改动。`config/`、`debug/`、`logs/` 和本更新器会保留。

## 备份与回滚

更新器先核对 SHA-256、ZIP、项目名称、版本、入口和 x64 运行环境。通过检查后，在替换文件前自动备份。只查版本或下载失败不会替换已有备份。

首次使用更新器时，任务目录之外且新包未包含的文件会保留。后续更新仅清理上次发行清单内、内容未被修改的过期文件。

备份位于 `MaaAshArms.exe` 同目录下的 `.maa-updater/backup/`，只保留最近一次成功更新或回滚前的状态。

- `files/` 按原路径保存将被覆盖或删除的旧文件，包括客户端、运行库、`interface.json`、`agent/` 和 `resource/`，并保存整个 `config/`。日志和调试文件留在原处。
- `record.json` 记录项目、版本、备份时间、文件路径和 SHA-256。原本不存在的文件会被标记，回滚时可移除本次新增的文件。

退出客户端后按 `3` 查看备份版本和时间。选 `1` 离线回滚程序并保留当前配置，选 `2` 同时还原备份时的配置，**会覆盖后续修改并删除后来新增的配置文件**。回滚成功后，刚才的版本成为新备份，可再次回滚切回。

更新中断时，请保留整个 `.maa-updater/` 并重新运行更新器。程序会按事务记录恢复。需要长期保留某个版本时，请自行另存完整客户端目录。

## GitHub 代理

按 `4` 后直接输入如 `http://127.0.0.1:10809` 或 `socks5://127.0.0.1:10809`，端口按本机代理软件填写。也可输入 `1` 跟随系统环境（默认），`2` 直连，`0` 取消。支持 HTTP、HTTPS、SOCKS5 和 SOCKS5H，不接受含账号密码的地址。

代理仅用于 GitHub 的版本查询、指定版本、自动回退和发行包下载，包括重定向和分段请求。MirrorChyan 的版本检查、CDK 查询、授权和下载均忽略系统、环境和手动配置的代理。

## 更新源

本项目的 [镜像发布流程](https://github.com/melancholyFishAndWater/MaaAshArms/blob/main/.github/workflows/mirrorchyan_release.yml) 使用 `MaaAshArms` 多平台资源。更新器请求 `windows/amd64`。自动模式先用空 CDK 查询版本，镜像检测失败时通过 [GitHub Releases](https://github.com/melancholyFishAndWater/MaaAshArms/releases) 查版本。确认下载后，更新器用单连接下载镜像整包。没有 CDK 或授权失败时，自动模式只尝试同标签的 GitHub 包。完整性校验失败即停止。

按 `5` 输入 CDK 时每个字符显示为 `*`，回车后显示接收的字符数并自动查询一次状态和有效期，留空回车取消。**输入后自动查询、按 `C` 手动查询和申请下载链接都可能消耗当日下载额度。** 返回主菜单不会重复查询。错误码见 [MirrorChyan 文档](https://github.com/MirrorChyan/docs/blob/main/ErrorCode.md)。

### CDK 保存与清除

菜单输入的 CDK 查询成功且未显示过期后，会**自动加密保存**到 `.maa-updater/credentials.dat`。主菜单的“CDK 存储”显示保存结果。查询或写入失败会保留原文件，可按 `C` 重新验证。下次打开菜单只在本机读取，显示“已从本机加载”，不会自动消耗查询额度。按 `C` 可查看有效期。更新、回滚和重置常用设置均不会替换凭据。

按 `X` 清除当前 CDK 和本机凭据文件，保留设置和回滚备份。停用临时更新器时可先按 `X` 再删除 EXE。不要分享凭据文件。换电脑或 Windows 账户后若无法读取，请按 `5` 重新输入。

凭据使用 Windows 当前用户的 DPAPI 加密，附加熵包含固定用途标识和每次保存时生成的随机数。程序不向 Windows 凭据管理器写入条目。同一账户下运行的其他程序仍可能访问凭据。

脚本可用进程环境变量 `MAAASHARMS_MIRRORCHYAN_CDK` 传入临时 CDK。启动菜单时非空环境变量优先于本机记录，变量值不会自动保存。按 `X` 无法修改父终端的环境变量。请勿将 CDK 放入命令参数或普通配置文件。

## 命令行

```powershell
.\MaaAshArmsUpdater.exe info
.\MaaAshArmsUpdater.exe --project "D:\Games\MaaAshArms" check --json
.\MaaAshArmsUpdater.exe update --yes
.\MaaAshArmsUpdater.exe update --source mirrorchyan --yes
.\MaaAshArmsUpdater.exe check --source github --proxy http://127.0.0.1:10809
.\MaaAshArmsUpdater.exe update --source github --proxy socks5://127.0.0.1:10809 --threads 8 --yes
.\MaaAshArmsUpdater.exe rollback --yes
```

`check`、`versions` 和 `update` 可用 `--proxy` 指定 GitHub 代理，或用 `--no-proxy` 让 GitHub 直连。`cdk check` 不接受代理参数。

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
