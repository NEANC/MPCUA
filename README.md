# MaaAshArms 临时更新器

本分支提供 MaaAshArms 专用版。通用 MaaPiCli 更新器请见 [MPCUA 主分支](https://github.com/NEANC/MPCUA/tree/master)。

在 [MaaAshArms](https://github.com/melancholyFishAndWater/MaaAshArms) 内置更新不可用时，使用本分支的 `MaaAshArmsUpdater.exe` 更新 **Windows x64 桌面版**，包括客户端、MaaFramework、Python 运行时和任务资源。运行更新器无需安装 Rust 或 Python。

## 使用

1. 结束任务并退出 MaaAshArms。把 `MaaAshArmsUpdater.exe` 放到 `MaaAshArms.exe` 和 `interface.json` 所在目录。首次使用请先从 [GitHub Releases](https://github.com/melancholyFishAndWater/MaaAshArms/releases) 下载并解压 Windows x86_64 整包。空目录无法直接安装。
2. 双击更新器，主菜单会自动检查并显示最新版本。若提示“未找到 interface.json”，按任意键退出，确认上述三个文件在同一文件夹内，再双击更新器。也可在命令行使用 `--project` 指定项目目录。
3. 需要 GitHub 代理时按 `4` 输入地址。按 `5` 可输入或粘贴 MirrorChyan CDK，留空回车取消。未配置时显示“配置 CDK”，已有 CDK 时显示“更换 CDK”。
4. 按 `1` 查看摘要，按 `0` 返回主菜单。也可以在摘要页按 `2` 查看完整更新日志，看完后按任意键返回主菜单。
5. 有新版时，在主菜单按 `U` 或 `u` 直接执行更新。核对版本、安装目录和包型后，输入 `y` 确认安装，直接回车则取消。看到“更新完成”后再启动客户端。

主菜单和摘要共用检查结果。检查较慢时可以先操作菜单，按 `1` 查看结果。检查失败后按 `1` 会匿名重试。查看摘要和日志不会申请下载链接。

交互菜单切换页面时会清空当前终端的显示内容和终端支持清除的滚动历史。“无需更新”、操作结果和错误信息会单独显示，按任意键返回主菜单。启动失败时按任意键退出。重定向输出会保留记录，不会额外等待按键。

**MirrorChyan 可能在你确认安装前扣减额度。** 启动时若已有 CDK，更新器会用当前版本和 CDK 查询新版。按 `U` 会复用启动时取得的下载链接。若有 CDK 但缺少可用链接，更新器会直接申请链接，无需单独确认。下载失败后会匿名刷新版本，再次执行更新可能重新扣次。

主菜单直接显示常用设置。按 `6` 切换更新频道，`7` 调整 GitHub 下载线程，`8` 查看项目信息。菜单检查固定优先 MirrorChyan，失败后回退 GitHub。旧设置中的更新来源会自动改为这一行为。命令行的 `--source` 参数仍按指定来源工作。`R` 只重置常用设置，清除 CDK 请按 `X`。

主菜单和项目信息显示 `MaaAshArms.exe` 对应的 UI。更新器读取入口的 Windows 产品名和文件描述，再核对运行库位置。若入口与唯一的运行库布局矛盾，显示“未知”。`info --json` 的 `client_ui` 字段对应 `MXU`、`MFAAvalonia` 或 `null`。

入口没有可识别的产品信息时，只有一套布局且有配套文件才推断 UI。MXU 需同时有 `maafw/MaaFramework.dll` 和 `MXU-NOTICE`。MFAAvalonia 需同时有 `MFAAvalonia.dll`、`MFAAvalonia.runtimeconfig.json` 和 `runtimes/win-x64/native/MaaFramework.dll`。两套布局共存时以入口信息为准，仍无法识别则显示“未知”。

**界面识别只用于显示。** 更新器不会按当前 UI 筛选发行包，更新后 UI 可能改变。全量包仍须包含 `maafw/MaaFramework.dll`，仅有旧版 `runtimes/` 布局的 MFAAvalonia 包无法通过全量安装校验。

菜单修改的 GitHub 代理、频道和线程数会自动保存到客户端目录下的 `.maa-updater/settings.json`，下次打开菜单时恢复。更新和回滚不会覆盖它。CDK 和有效期不写入此文件。命令行子命令独立使用参数和默认值，不读写菜单设置或已保存的 CDK。

默认使用 Beta 频道，可获取内测版和正式版。安装确认页会显示实际来源、包型和下载大小。两种更新均保留 `config/`、`debug/`、`logs/` 和本更新器。

| 来源 | 更新方式 | 对本地文件的影响 |
| --- | --- | --- |
| MirrorChyan | 可用时增量，服务端也可能返回全量 | 增量只按 `changes.json` 新增、替换、删除文件和目录。未变更文件保留，含其他文件的旧目录不会递归删除。 |
| GitHub | 始终全量，包括指定版本和自动回退 | 两个来源的全量包都按 [上游更新说明](https://github.com/melancholyFishAndWater/MaaAshArms/blob/main/docs/zh_cn/manual/updates.md) 替换 `resource/`、`agent/` 和 `interface.json`，**会移除这两个目录中的自定义文件**。 |

手动修改过的文件如被列为替换或删除项，仍会被更新。请提前另存重要改动。客户端文件缺失、手动混装过其他版本或增量校验失败时，按 `2` 选择相应版本，通过 GitHub 全量安装。

## 备份与回滚

更新器先用本次下载源提供的 SHA-256 核对 ZIP，再解压到临时目录，检查文件路径、项目和版本。增量包还要核对本地基线、清单路径和包内增改文件。替换前自动备份，安装后验证结果。只查版本或下载失败不会替换已有备份。

首次全量更新会保留任务目录之外且新包未包含的文件。后续全量更新在这些位置只清理上次发行清单内、内容未被修改的过期文件。

备份位于 `MaaAshArms.exe` 同目录下的 `.maa-updater/backup/`，只保留最近一次成功更新或回滚前的状态。

- `files/` 按原路径保存将被覆盖或删除的旧文件，并保存整个 `config/`。增量更新时不会重复备份未变更的程序和资源。日志和调试文件留在原处。
- `record.json` 记录项目、版本、备份时间、文件路径和 SHA-256。增量备份还记录适用版本和目录状态，回滚只撤销这次增量涉及的文件与目录。请使用支持增量的更新器回滚。新版也能读取旧版全量备份。

退出客户端后按 `3` 查看备份版本和时间。选 `1` 离线回滚程序并保留当前配置，选 `2` 同时还原备份时的配置，**会覆盖后续修改并删除后来新增的配置文件**。回滚成功后，刚才的版本成为新备份，可再次回滚切回。

更新中断时，请保留整个 `.maa-updater/` 并重新运行更新器。程序会按事务记录恢复。需要长期保留某个版本时，请自行另存完整客户端目录。

## GitHub 代理

按 `4` 后直接输入如 `http://127.0.0.1:10809` 或 `socks5://127.0.0.1:10809`，端口按本机代理软件填写。也可输入 `1` 跟随系统环境（默认），`2` 直连，`0` 取消。支持 HTTP、HTTPS、SOCKS5 和 SOCKS5H，不接受含账号密码的地址。

代理仅用于 GitHub 的版本查询、指定版本、自动回退和发行包下载，包括重定向和分段请求。MirrorChyan 的版本检查、CDK 查询、授权和下载均忽略系统、环境和手动配置的代理。

## 更新源

本项目的 [镜像发布流程](https://github.com/melancholyFishAndWater/MaaAshArms/blob/main/.github/workflows/mirrorchyan_release.yml) 使用 `MaaAshArms` 多平台资源。更新器请求 `windows/amd64`，在 `current_version` 中传入本地版本。按照 [下载与安装](https://github.com/MirrorChyan/docs/blob/main/Integration.md#下载与安装) 和 [增量更新指南](https://github.com/MirrorChyan/docs/blob/main/Incremental.md)，以授权响应中的 `update_type` 决定包型，使用同一响应的地址和摘要，单连接下载。链接过期请重新检查更新。

主菜单在没有 CDK 时匿名查询；存在 CDK 时，启动检查会以客户端当前版本查询 MirrorChyan，并在有新版时复用响应中的下载链接。命令行 `check` 始终使用空 CDK。自动模式下，携带 CDK 的启动查询失败后会匿名重查；匿名查询也失败时回退到 [GitHub Releases](https://github.com/melancholyFishAndWater/MaaAshArms/releases)。下载链接缺失或授权失败时，自动模式按同一目标版本回退 GitHub 全量包。校验失败立即停止。

“MirrorChyan 状态”显示“可用”表示本地 `interface.json` 声明了 `mirrorchyan_rid: "MaaAshArms"` 和 `mirrorchyan_multiplatform: true`。这项判断只读取项目配置。网络请求结果请看“最新版本”和检查提示，凭据是否有效请看“CDK 状态”。

按 `5` 输入或粘贴 CDK，输入内容以星号显示，括号中实时显示总字符数。左右方向键移动光标，退格键删除前一个字符，`Delete` 删除光标处的字符，在末尾也能删除最后一个字符。按 `Esc` 或留空回车取消。

回车后自动查询并单独显示本次输入的字符数、CDK 状态、有效期和保存结果。按任意键返回。新 CDK 无效、已过期或查询失败时，主菜单仍使用原凭据、有效期和已取得的下载链接。首次配置失败则保持“未设置”。错误码见 [MirrorChyan 文档](https://github.com/MirrorChyan/docs/blob/main/ErrorCode.md)。

输入后自动查询、按 `C` 手动查询和 `cdk check` 都先用空 CDK 向 MirrorChyan 获取最新版本，再把该版本原样作为 `current_version`，携带 CDK 查询同一频道和平台。第一步失败就停止，不发送 CDK。第二步未返回 `cdk_expired_time` 时显示“未知”，不会为获取有效期而重试下载授权。

按[官方说明](https://github.com/MirrorChyan/docs/blob/main/Integration.md#下载与安装)，单纯检查版本不扣次数，申请下载地址会扣次数。`5` 输入后自动查询、`C` 手动查询和 `cdk check` 均先匿名获取最新版本，再携带 CDK 查询同一版本，因此这两个步骤之间若恰好发布新版本，服务端仍可能返回下载地址并扣次。主菜单启动时携带 CDK 的查询则使用本地当前版本，若有新版可能直接返回下载地址。命令行 `check` 始终空 CDK。

### CDK 保存与清除

菜单输入的 CDK 查询成功且未显示过期后，会**自动加密保存**到 `.maa-updater/credentials.dat`。主菜单的“CDK 存储”显示保存结果。若验证通过但写入失败，新 CDK 仅本次运行有效，原文件保留，可按 `C` 重新查询并重试保存。下次打开菜单会读取本机凭据，并在启动检查时携带它查询 MirrorChyan。有新版时可能申请下载链接并扣减额度。按 `C` 可查看有效期。更新、回滚和重置常用设置均不会替换凭据。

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

`check` 有更新时返回 `10`，无需更新时返回 `0`。脚本中 `--yes` 会跳过确认。`--source mirrorchyan` 只使用镜像，下载需要 CDK。`update --tag` 使用 GitHub 指定版本，允许降级，旧版可能无法读取新版配置。`update --json` 安装成功后返回 `update_type`（`incremental` 或 `full`）和 `filesize`（字节，未知时为 `null`）。更多参数见 `--help`。

## 本地构建

使用 Windows x64 的稳定版 Rust 和对应的链接工具。构建产物为 `target/release/MaaAshArmsUpdater.exe`。

主菜单和 `MaaAshArmsUpdater.exe --version` 都显示更新器版本。构建时从 Git 读取当前提交短哈希，格式为 `v1.3.0 <提交短哈希>`。无法读取 Git 提交时只显示基础版本。运行时无需安装 Git。

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

本项目采用 [MIT 许可证](./LICENSE)。
