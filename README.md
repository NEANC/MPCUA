# MPCUA（MaaPiCli Update Assistant）

MaaUpdater v1.0.0 是面向 MaaFramework / MaaPiCli 项目的 Windows x86_64 外部更新器。它由 Rust 编写，单文件运行，一次管理一个目录。无需 Python、管理员权限或 `config.ini`，项目目录需可写。

需要更新 MaaAshArms 桌面版时，请使用 [Temporary/MaaAshArms 分支的专用更新器](https://github.com/NEANC/MPCUA/tree/Temporary/MaaAshArms)。

## 快速开始

将 `MaaUpdater.exe` 放在 `interface.json` 和 `MaaPiCli.exe` 旁边，M9A 使用 `M9A.exe`。双击后自动检查新版本，安装前请先退出项目客户端。找不到项目时，窗口会给出放置说明，按键后退出。

| 快捷键 | 操作 |
| --- | --- |
| `U` / `1` | 执行更新 / 查看更新摘要。摘要页只读，可查看完整日志 |
| `2` / `3` | 浏览 GitHub 发行版或输入标签 / 从本地备份回滚 |
| `4` / `6` / `7` | 设置 GitHub 代理 / 选择更新频道 / 设置 GitHub 下载线程数 |
| `5` / `C` / `X` | 配置或更换 CDK / 查询状态 / 清除本项目的 CDK，仅在项目支持镜像时启用 |
| `8` / `R` / `0` | 查看项目信息 / 恢复默认设置 / 返回或退出 |

切换页面会清屏，结果页按任意键返回。菜单将设置自动保存到项目下的 `.maa-updater/settings.json`。重置设置不会清除 CDK 和备份。回滚项目配置也不会改变更新器设置。

一次性子命令独立使用参数和环境变量，不读取菜单设置或凭据管理器。只想查看本地信息时可运行 `info`。

```powershell
.\MaaUpdater.exe info
.\MaaUpdater.exe --project "D:\Games\M9A" check --json
.\MaaUpdater.exe update --yes
.\MaaUpdater.exe update --channel beta --source github --threads 4 --yes
.\MaaUpdater.exe versions --page 1
.\MaaUpdater.exe update --tag v4.16.0 --asset "M9A-win-x86_64-v4.16.0-PiCLI.zip" --yes
.\MaaUpdater.exe rollback --yes
.\MaaUpdater.exe rollback --restore-config --yes
.\MaaUpdater.exe cdk check --yes
```

未指定 `-p` / `--project` 时使用更新器所在目录。用 `--help` 或 `update --help` 查看参数。通过管道、重定向或 `--json` 调用安装、回滚和额度查询必须提供 `-y` / `--yes`。降级后新版配置可能无法使用。自动化脚本应在指定旧标签前确认兼容性。

## 识别与选包

- 按 [ProjectInterface V2](https://maafw.com/docs/3.3-ProjectInterfaceV2/) 读取 JSON 或 JSONC。入口缺失、同时有多个客户端时仍可查看信息，禁止安装。识别时不会运行项目程序。
- 标准项目使用 PI 的 `github` 仓库。项目 ID 为 `m9a`、仓库为 `MAA1999/M9A` 或 `MAA1999/m9a-cli` 且入口为 `M9A.exe` 时，使用 [M9A PiCLI 发行仓库](https://github.com/MAA1999/m9a-cli/releases)。[主项目的镜像发布流程](https://github.com/MAA1999/M9A/blob/main/.github/workflows/mirrorchyan.yml) 尚未确认独立 PiCLI 资源，禁用该项目的镜像。
- 默认 `stable`。选 `beta` 可使用正式版、Beta 和 RC，`alpha` 接受全部可识别预发布。普通检查不会自动降级。`--tag`、`--asset` 只使用 GitHub，和显式 `--source mirrorchyan` 互斥。多个候选包须手动选择或通过完整文件名指定。
- 只安装 Windows x64 整包 ZIP。包根目录应包含项目声明和对应客户端。GitHub 优先采用资产的 `digest`，缺失时查找发布说明同一行精确对应文件名的 SHA-256。缺少有效摘要可查看，禁止安装。安装前核对摘要、路径、项目 ID、目标版本、客户端与 PE 架构。
- GitHub 默认使用 4 个下载线程，可设置 `-t 1` 至 `-t 32`。服务器不支持分段时使用完整响应。发布页连接失败时通过 [GitHub 资产接口](https://docs.github.com/en/rest/releases/assets#get-a-release-asset) 请求同一资产，继续核对原 SHA-256。GitHub 查询及下载默认跟随系统环境。`--proxy http://127.0.0.1:7890` 或 `--proxy socks5://127.0.0.1:10809` 可手动指定无凭据的代理地址。`--no-proxy` 禁用 GitHub 代理。代理设置不影响 MirrorChyan。

## MirrorChyan 与 GitHub

标准项目需在 PI 中明确声明 `mirrorchyan_multiplatform`，并使用标明客户端的专用 RID，例如 `Example-PiCLI` 或 `Example_MaaPiCli`。以连字符、下划线或点分隔的 PiCLI 或 MaaPiCli 标识不区分大小写。未确认用途的通用 RID 在自动模式下走 GitHub。

主菜单的「MirrorChyan 状态」显示项目是否满足本地接入条件。「可用」只说明入口、RID 和平台声明匹配。网络查询结果见「最新版本」，凭据验证结果见「CDK 状态」。

- 菜单启动时，有 CDK 就携带本地版本和 CDK 查询一次，无 CDK 则匿名查询。授权请求失败后，先匿名重查镜像，再按需回退 GitHub。未启用镜像的项目直接查询 GitHub。命令行 `check` 始终匿名。
- **启动查询可能消耗下载额度。** 有新版时，菜单可在本次运行中复用同一响应的有效整包地址。收到增量包时，主线只展示版本信息，执行更新时另行请求同版本整包，可能再次扣次。镜像下载仅使用一个连接。详见 [MirrorChyan 接入文档](https://github.com/MirrorChyan/docs/blob/main/Integration.md)。
- 自动模式没有可用 CDK 或授权失败时，按已选标签匹配 GitHub 整包。显式指定来源时直接报告错误。整包校验失败立即停止。

### CDK 的验证和保存

按 `5` 输入 CDK，星号和计数显示输入进度。支持方向键、退格、Delete 和 Esc。回车后先匿名获取最新标签，再带 CDK 按该标签查询。`C` 和 `cdk check` 采用同样的查询方式。若两次请求之间恰逢发版，仍可能返回下载地址并扣次。接口没有提供有效期时显示「未知」。验证失败或已过期时保留原凭据。

Windows 菜单会自动保存通过验证的手动输入。每次保存都会生成新的 AES-256-GCM 密钥和随机数。恢复 CDK 需要同时取得以下两份数据。

| 位置 | 保存内容 |
|---|---|
| 项目目录 `.maa-updater/cdk.dat` | CDK 密文、随机数、认证标签和记录索引，按 Windows 用户、安装目录、项目 ID 和 RID 区分 |
| [Windows 凭据管理器](https://learn.microsoft.com/windows/win32/api/wincred/nf-wincred-credwritew) | 格式标识和由当前用户 [DPAPI](https://learn.microsoft.com/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) 保护的 AES 密钥 |

首次读取旧版主线凭据时，更新器会自动迁移，沿用 `MaaUpdater/MirrorChyan/v1/` 开头的凭据名称。更新器先写入并回读验证新密文，再替换系统凭据，确认读回新密钥后才清理旧密文。迁移未完成时，下次启动会重新检查。旧版更新器无法读取迁移后的记录。

更换 CDK 时，若菜单显示「保存未确认」，已验证的新值仍可在本次运行中使用。按 `C` 可重新查询并尝试保存。

- 移动或删除项目前，按 `X` 清除当前用户在本项目的系统凭据和本地密文。文件中没有其他记录时会同时删除 `cdk.dat`。重置设置、更新和回滚不会清除 CDK。
- 移动安装目录、更换 Windows 用户或缺少任一份数据时，按 `5` 重新配置。若文件损坏，更新器会保留文件并提示错误。请勿把 `cdk.dat` 当作可独立恢复的备份。分开存储仍无法防止具有当前用户权限的恶意程序同时读取两处数据。
- `MAA_UPDATER_MIRRORCHYAN_CDK` 临时覆盖已保存的值，也兼容旧变量 `M9A_UPDATE_ASSISTANT_MIRRORCHYAN_CDK`。环境变量和子命令输入不会自动保存。按 `X` 会同时清除会话和本项目保存的值，外部环境变量仍由调用者管理。

| 接口反馈 | 处理方式 |
| --- | --- |
| GitHub 400、401、403、404、410、422、451 | 核对仓库、标签、权限和资源状态。刚发布的版本可能仍在同步 |
| GitHub 403 限流、429 | 按 `Retry-After`、额度耗尽时的 `X-RateLimit-Reset` 或默认 60 秒等待 |
| GitHub 408、500、502、503、504 和网络错误 | 间隔 10 秒重试，含首次最多 3 次 |
| MirrorChyan 7001～7005、8009 | 核对 CDK 有效期、下载额度和资源授权 |
| MirrorChyan 8001～8004 | 核对 RID、平台、架构与频道 |

详见 [GitHub API 限流说明](https://docs.github.com/zh/rest/using-the-rest-api/troubleshooting-the-rest-api#rate-limit-errors) 和 [MirrorChyan 业务码](https://github.com/MirrorChyan/docs/blob/main/ErrorCode.md)。

## 安装与恢复

首次保存设置、保存或迁移 CDK、安装更新时，会在项目下创建 `.maa-updater/`。预留下载、解压和备份空间。首次保留发行包之外的文件，此后通过 `manifest.json` 只移除清单内未被修改的过期文件。整包中的 `config/` 不覆盖本地配置。包内有 `MaaUpdater.exe` 时更新项目内的副本，未随包提供时保留现有副本。用 `--project` 操作其他项目不会更新外部副本。

更新前保存将被修改的文件和配置。安装失败回放快照，异常中断后下次启动优先处理 `transaction.json`。请保留 `staging/` 和 `backup/`，退出占用程序后重试。离线回滚默认保留当前配置，`--restore-config` 会恢复备份时整份配置并移除之后新增的配置文件。每次成功操作只保留操作前的一版，不能替代长期备份。

## 自动化

`--json` 模式的标准输出只有一个 JSON 对象。失败时读取 `error.category`、`error.code`、`error.message`、`error.http_status`、`error.business_code` 和 `error.retry_after`（秒）。可选值缺失时为 `null`。脚本请单独处理 `check` 的退出码 `10`。

| 退出码 | 含义 |
| --- | --- |
| 0 | 操作成功或无需更新 |
| 1 / 2 / 3 | 运行错误 / 参数或授权缺失 / 项目识别失败 |
| 4 / 5 / 6 | 更新源不可用 / 选包失败或歧义 / 下载失败 |
| 7 / 8 / 9 | 校验失败 / 安装失败或占用 / 回滚失败或无备份 |
| 10 / 11 / 130 | 发现新版本 / CDK 错误 / 用户中断 |

## 本地开发

使用 Windows x64 的稳定版 Rust 工具链。核心库位于 [updater-core](crates/updater-core/src/lib.rs)，命令行位于 [updater-cli](crates/updater-cli/src/main.rs)。构建产物为 `target/release/MaaUpdater.exe`。

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

## 构建与发布

[构建并发布](.github/workflows/Releases.yml) 在 `master` 上检查 Rust 格式、运行 Clippy 和测试，并构建 Windows x64 程序。普通推送和手动运行只生成构建产物和摘要预览。

发布通用版时，标签须与 `MaaUpdater.exe --version` 一致，例如 `v1.0.0`。推送 `v1.*` 标签后，工作流会按[提交类型](.github/cliff.toml)生成分组更新日志，附上程序和 SHA-256 校验文件的下载链接。带预发布后缀的标签将生成预发布版本。

本项目采用 [MIT 许可证](./LICENSE)。
