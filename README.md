# MPCUA（MaaPiCli Update Assistant）

MaaUpdater v1.0.0 是面向 MaaFramework / MaaPiCli 项目的 Windows x86_64 外部更新器。它由 Rust 编写，单文件运行，一次管理一个目录。无需 Python、管理员权限或 `config.ini`，项目目录需可写。

如需原有的 MaaAshArms 定制交互，可继续使用 [Temporary/MaaAshArms 分支的专用更新器](https://github.com/NEANC/MPCUA/tree/Temporary/MaaAshArms)。

## 快速开始

将 `MaaUpdater.exe` 放在 `interface.json` 和客户端入口所在目录。更新器会识别已安装的客户端，无需固定使用 `MaaPiCli.exe`。双击后自动检查新版本，安装前请先退出项目客户端。找不到项目时，窗口会给出放置说明，按键后退出。

| 快捷键 | 操作 |
| --- | --- |
| `U` / `1` | 执行更新 / 查看更新摘要。摘要页只读，可查看完整日志 |
| `2` / `3` | 浏览 GitHub 发行版或输入标签 / 从本地备份回滚 |
| `4` / `6` / `7` | 设置 GitHub 代理 / 选择更新频道 / 设置 GitHub 下载线程数 |
| `5` / `C` / `X` | 配置或更换 CDK / 查询状态 / 清除本项目的 CDK，仅在项目支持镜像时启用 |
| `8` / `9` / `F` | 查看项目信息 / 选择发行包 / 修复当前版本 |
| `R` / `0` | 恢复默认设置 / 返回或退出 |

切换页面会清屏，结果页按任意键返回。菜单将设置自动保存到项目下的 `.mpcua/settings.json`。重置设置不会清除 CDK 和备份。回滚项目配置也不会改变更新器设置。

一次性子命令独立使用参数和环境变量，不读取菜单设置或凭据管理器。只想查看本地信息时可运行 `info`。

```powershell
.\MaaUpdater.exe info
.\MaaUpdater.exe --project "D:\Games\M9A" check --json
.\MaaUpdater.exe update --yes
.\MaaUpdater.exe update --channel beta --source github --threads 4 --yes
.\MaaUpdater.exe versions --page 1
.\MaaUpdater.exe update --tag v4.16.0 --asset "M9A-win-x86_64-v4.16.0-PiCLI.zip" --yes
.\MaaUpdater.exe update --repair --yes
.\MaaUpdater.exe rollback --yes
.\MaaUpdater.exe rollback --restore-config --yes
.\MaaUpdater.exe cdk check --yes
```

未指定 `-p` / `--project` 时使用更新器所在目录。用 `--help` 或 `update --help` 查看参数。通过管道、重定向或 `--json` 调用安装、回滚和额度查询必须提供 `-y` / `--yes`。降级后新版配置可能无法使用。自动化脚本应在指定旧标签前确认兼容性。`--asset` 仅可指定当前客户端的 GitHub 包体，`--yes` 不代表同意切换客户端。

## 识别与选包

- 自动识别 MXU、MFAAvalonia、MFW-CFA、MWU 和 PiCLI 客户端，检查入口及配套运行库的 Windows PE 架构，不运行项目程序。唯一 UI 与 PiCLI 共存时优先识别 UI，并将 CLI 专属文件纳入保护。入口未知、多个 UI 冲突、架构不符或运行库证据矛盾时停止安装。
- 标准项目使用 PI 的 `github` 仓库。官方 M9A（项目 ID 为 `m9a`，声明仓库为 `MAA1999/M9A` 或 `MAA1999/m9a-cli`）按本地客户端选择对应仓库，UI 使用 [M9A 发行仓库](https://github.com/MAA1999/M9A/releases)，纯 PiCLI 使用 [M9A PiCLI 发行仓库](https://github.com/MAA1999/m9a-cli/releases)。手动浏览可查看同一标签下两个仓库的发行包。
- 默认 `stable`。选 `beta` 可使用正式版、Beta 和 RC，`alpha` 接受全部可识别预发布。普通检查不会自动降级。`--tag`、`--asset` 只使用 GitHub，和显式 `--source mirrorchyan` 互斥。
- 下载前先核对 Windows x64、ZIP 整包、发布标签、文件名和摘要。优先读取 GitHub 资产的 `digest`，缺失时查找发布说明同一行精确对应文件名的 SHA-256。下载完成后还会核对文件大小、SHA-256、包内项目、仓库、版本、客户端、入口、运行库与 PE 架构。不一致时终止安装。
- GitHub 的附件元数据没有 RID。更新器用 PI 声明的仓库和项目 ID 定位规则，需要 RID 时逐字核对本地值，再从附件名的完整标记判断客户端。`MFA`、`MFAA` 和 `MFAAvalonia` 都表示 MFAA，项目名中的 `MyMXUTool` 不会被当作 MXU。没有标记的包必须命中明确的项目规则，即使该版本仅有一个 ZIP 也不会试下载。
- 只有唯一匹配当前客户端的包可自动安装。按 `9` 查看同标签的 GitHub 包体和已核验的镜像授权包。列表显示推荐、可选、切换客户端或不可选的原因。浏览不会下载 ZIP，也不会申请新链接。输入编号后按主菜单 `U` 执行，指定版本详情用 `1` 执行。`A` 恢复自动匹配，`0` 保留原选择并返回。
- 手选只在当前运行中有效，绑定规则摘要、版本、来源、仓库、文件名、客户端、架构和 SHA-256。安装前发现信息变化会要求重选。只有在菜单里手选 GitHub 全量包才能切换客户端。确认页会列出新旧客户端、版本、下载大小、可能需要的旧版核验包和配置风险。取消时两个包都不会下载。成功安装或回滚后恢复自动匹配。
- GitHub 默认使用 4 个下载线程，可设置 `-t 1` 至 `-t 32`。服务器不支持分段时使用完整响应。发布页连接失败时通过 [GitHub 资产接口](https://docs.github.com/en/rest/releases/assets#get-a-release-asset) 请求同一资产，继续核对原 SHA-256。GitHub 查询及下载默认跟随系统环境。`--proxy http://127.0.0.1:7890` 或 `--proxy socks5://127.0.0.1:10809` 可手动指定无凭据的代理地址。`--no-proxy` 禁用 GitHub 代理。代理设置不影响 MirrorChyan。

## 在线兼容规则

内置基线见 [builtin.json](crates/updater-core/src/compat/builtin.json)。例如 MaaAshArms 的 `beta.110` 与 `beta.111` 使用同一 RID 和文件名格式，前者归属 MFAA，后者归属 MXU。自动更新不能跨越这个客户端分界。只有手选并确认才允许切换。早期无 RID 的版本单独按标签处理，未核实的新版不会沿用旧版例外。

菜单和在线命令优先访问 GitHub Raw，失败后尝试 jsDelivr。Raw 沿用 GitHub 代理，备用站直连。请求只含固定规则路径和条件请求头，不传项目路径、RID 或 CDK。每次刷新最多约 3 秒，签名文件上限 512 KiB。`info`、回滚和中断恢复不请求规则。`check`、`versions`、`cdk check` 不写入或迁移本地状态。

菜单及安装命令将已验签的完整快照缓存到 `.mpcua/cache/compatibility.json`，一般复用 6 小时，临近到期会提前刷新。查版遇到缓存未收录的项目且未匹配到包时可再刷新一次。首次离线使用内置规则。已知更高修订过期或缓存损坏时，仍可查看版本，取得有效规则前会暂停下载。请保留缓存，删除它会丢失该目录已见的最高修订。

### 维护与发布

#### 手动签发 JSON

打开 [兼容规则 JSON · 签发并发布](https://github.com/NEANC/MPCUA/actions/workflows/compat.yml)，点击 **Run workflow**，选择 `master`，勾选 **强制签发并发布** 后运行。仅仓库所有者可操作。工作流直接读取 `compat/projects.json`，不扫描上游、不创建 Issue。签发成功后，正文和签名一起写入 `compat`。

勾选后，若修订号与线上一致，工作流会自动将修订号加一，即使规则没有改动。若已有更高的修订号，则沿用该值。低于线上修订、旧签名损坏或规则格式错误时仍会停止。不勾选时沿用原有流程，需先提交更高修订的正文。

#### 每日自动检查

[同步项目兼容规则](.github/workflows/compat-sync.yml) 从 `master` 每天北京时间 04:17 运行。在 Actions 手动运行时默认仅预览，摘要列出可自动签发和需要确认的版本。勾选发布后才同步待办并签发符合条件的规则。

- 扫描合并 MaaFramework README「应用程序」、已签发的项目以及 [sources.json](.github/sources.json) 的 `watch` 列表。每批最多查询 50 个仓库。普通项目只看最近一条发行记录，自动维护的项目检查最近 12 条，包含预发布。长期停用后需人工核查更早的遗漏版本。
- 扫描最多运行 2 分钟。没有新规则且距离到期超过 30 天时，不启动 Rust 构建、签名或发布。工作流不下载发行包，不执行外部仓库的代码，不使用 CDK。
- 兼容 JSON 只维护例外。普通项目的 Windows x64 整包能按文件名明确区分客户端时，扫描跳过源码查询，不创建 Issue，也不接受旧待办写入。缺少客户端标记的包和已有特殊规则的项目继续核验。M9A 与 m9a-cli 保留已有分仓规则。上游从列表消失不会删除已有规则。
- 自动扩展要求仓库名与 ID、项目声明、RID、打包文件 Git 对象、唯一 Windows x64 附件名及其 SHA-256 均符合策略。客户端、RID 或打包方式变化时，该版本暂停自动签发。有足够证据时交给维护者在 Issue 确认，其余情况仅在扫描摘要中提示。
- 签名前和发布前只对有新增版本的跟踪仓库读取完整 Git 标签列表。相同客户端、RID 和附件模板的单包规则，只有附件和镜像范围一一对应且没有未核实的中间标签时才一起合并。允许连续的预发布序号、同版本转正和同一小版本的相邻补丁。缺号、待确认、忽略或无法判定的标签会隔开区间。手动审批只授权当前标签。
- 临期时将有效期续至检查日起 365 天，同批变更只递增一次修订号。仅续签时无需读取上游标签。

#### 共用 RID 的项目如何换客户端

维护者只需在首次接入或换端时选择一次跟踪标签，再合并机器人生成的 PR。[sources.json](.github/sources.json) 的 `changes` 按版本号记录起点。MaaAshArms 的 Windows x64 整包沿用同一个文件名模板和 RID，目前只需记录两次客户端选择。

```json
[
  { "from": "v1.0.0-beta.105", "client": "MFAA" },
  { "from": "v1.0.0-beta.111", "client": "MXU" }
]
```

CI 取不晚于目标版本的最近变化点。首个起点之前沿用独立的历史例外，`beta.110` 对应 MFAA，`beta.111` 起按 MXU 核实。只有已签发的附件和镜像都支持该起点，且新版本的打包证据通过核验，才会扩展最后一段。客户端仍读取 `compat` 分支上的签名闭区间，未核实的未来版本不会获得镜像授权。同版多包不会共用一条镜像授权。

更换 RID 或文件名模板时，跟踪 PR 会在历史变化点保留旧值。如果只是打包文件变化，重新确认跟踪后只更新文件证据和 `baseline`，不会再添加一条相同的客户端记录。日常发版无需修改维护配置或填写结束版本。

#### 在 GitHub 上确认待办

打开机器人创建的 **[兼容]** Issue，查看发布页、仓库内的项目声明、打包文件、RID、完整文件名和 SHA-256。核实后在右侧 **Labels** 选择正文列出的一个标签。暂不处理可以保留 Issue，不占用运行器。

| 选择 | 结果 |
| --- | --- |
| `本版 · MXU` 等客户端标签 | 确认该版本未标记的包。已标注的其他包保留原客户端 |
| `本版 · 按文件名` | 已收录的特殊项目改为多包时，一次确认同版所有已标注客户端的包 |
| `跟踪 · MXU` 等跟踪标签 | 先发布本版，再提议更新变化点或打包证据。合并 PR 到 `master` 后才开始跟踪后续版本 |
| `忽略本版` | 保留规则并关闭当前版本的待办。后续版本仍会扫描 |

每轮最多新建 3 条 Issue。同一仓库和标签复用原待办，证据变化会清除旧选择。只有仓库所有者 NEANC 的首次点击事件有效。工作流核实仓库和操作者的数字 ID、实时管理员权限、机器人创建的待办和唯一处理标签。评论、表情、手动关单和重跑旧任务均不能批准或忽略版本。选错或存在多个处理标签时，先移除处理标签，再重新选择一个。

审批由上游发布标签对应的提交重建，重新核对附件摘要、项目身份和打包证据。签名流程只在 `master` 上使用 `compat-signing`。发布并核对 GitHub Raw 后，机器人回填结果并关闭待办。跟踪提议只改 [sources.json](.github/sources.json)。如果 GitHub 拒绝 Actions 自动开 PR，机器人会把已准备好分支、标题和说明的链接留在 Issue，点开并选择 **Create pull request** 后核对并合并即可。

只有标准版本、完整的 Windows x64 ZIP 及可核对的项目声明才能走标签审批。多个候选包最多允许一个没有客户端标记，公共 RID 不据此新增镜像授权。多份未标记包、仓库身份变化、缺少摘要或无法确定项目身份时，仅在扫描摘要中提示。长期跟踪还要求单包、可核对的镜像声明、稳定文件名模板和三份打包文件。上游改动这些文件后会暂停自动扩展。

#### 上线前检查

启用 Issues，确认 `master` 上的工作流及 `.github/sources.json` 只能由受信维护者修改，保护 `compat` 分支并保留签名任务的写入权限。仓库或所有者变更时，先更新审批脚本和工作流中的身份限制。只改 `.github/sources.json` 的 PR 运行规则测试，跳过 Windows 构建。若设置必需检查，请选用这类 PR 实际会运行的检查。

自动任务只接受与上一版签名正文逐字节一致的 `compat/projects.json`。存在未签发的手动修改时，先走下面的手动流程。发布时同时提交源文件和签名文件，若扫描后分支已变化，放弃本次写入。Raw 验证成功后，jsDelivr 缓存滞后只产生警告，无需重复签发。

#### 首次部署及特殊规则维护

1. 首次上线前，在 GitHub 建立独立的 `compat` 分支，复制内置基线为分支根目录的 `projects.json`。在受保护的 `compat-signing` 环境中只允许受信的 `master` 发布。将与 [内置公钥](crates/updater-core/src/compat/public-key.bin) 匹配的 Ed25519 私钥以 PKCS#8 DER 的标准 Base64 存入环境密钥 `MPCUA_COMPAT_PRIVATE_KEY`。私钥与 CDK 无关，禁止入库。自建版本需先生成自己的密钥对并把 32 字节原始公钥编入程序。
2. 每次维护完整快照，递增 `revision`，为 `expires` 设置未来的 UTC 到期时间。使用 `repo` 与 `project` 定位项目。`assets` 只接受已支持的客户端、完整文件名模板和闭区间 `from` / `to`，可选 `rid`。模板支持 `{tag}`、`{os}` 和 `{arch}`。单标签的两个端点须与原始标签一致。版本存在适用的文件名限制时，仅允许列表内的附件。`deny` 优先于允许项。`mirror` 省略时沿用项目接入条件，空列表关闭镜像，非空列表按 RID、客户端和可选版本区间限制。
3. 从受信主线运行 `cargo run --locked -p updater-core --example verify_compat -- --source projects.json` 核对格式。提交规则后，从 `master` 手动运行 [兼容规则 JSON · 签发并发布](.github/workflows/compat.yml)。工作流读取固定提交的纯 JSON，检查修订、到期时间和签名，将签名封装写入 `compat` 分支的 `v1/rules.json`，再核对 Raw 返回的文件。第一次上线先验证远端签名文件，再发布包含对应公钥的更新器。
4. 续签、撤销或恢复旧规则都要发布更高修订。撤销时可用 `deny` 明确禁用附件。禁止同修订改内容。仅新增项目例外无需重新发布 EXE。新增客户端、识别方法或安装协议仍需修改程序。

## MirrorChyan 与 GitHub

标准项目按 `interface.json` 提供的 `mirrorchyan_rid` 和 `mirrorchyan_multiplatform` 查询，不根据客户端名拼接 RID。官方 M9A 的纯 PiCLI 版本使用 GitHub 专用仓库。

主菜单的「MirrorChyan 状态」综合本地入口、RID、平台声明和当前兼容规则判断。「可用」只说明项目符合接入条件。网络查询结果见「最新版本」，凭据验证结果见「CDK 状态」。规则禁用镜像时不会删除已有 CDK，仍可按 `X` 清除。

- 普通项目启动时，有 CDK 就携带本地版本和 CDK 查询一次，无 CDK 则匿名查询。按版本区分客户端的 RID 先匿名查询目标版本，确认当前客户端适用后才发送 CDK。授权失败时优先复用或重查匿名结果，再按需回退 GitHub。未接入镜像、规则明确禁用该客户端时直接查询 GitHub。命令行 `check` 始终匿名。
- 首次使用镜像整包时，更新器通过同版本唯一匹配的 GitHub 资产摘要核对包体身份。无法核实时，自动模式回退同版本 GitHub。显式指定 MirrorChyan 时停止。下载地址和摘要须来自同一来源，完整性校验失败立即停止。
- 自动模式没有可用 CDK 或授权失败时，按已选标签匹配 GitHub 全量包。显式指定来源时直接报告错误。镜像下载仅使用一个连接。详见 [MirrorChyan 接入文档](https://github.com/MirrorChyan/docs/blob/main/Integration.md)。

### MirrorChyan 增量更新

启动时已有 CDK 且存在新版，可能取得限时下载链接并消耗额度。更新器只在本次运行中复用授权。手选包体或凭据失效时需要重新选择，不会静默换包。

- 增量要求已通过身份核验的镜像安装记录。项目、客户端、平台、RID、起始版本及所有受管文件的摘要均须吻合。安装时若需申请新链接且基线不完整，会请求全量包。已经取得增量包但下载前无法确认基线时，自动模式改查同标签的 GitHub 整包，显式镜像或手选增量时停止。
- 下载后核对包体 SHA-256 和根目录的 `changes.json`。支持文件增删改及目录增删，保留非空目录内用户新增的文件。仅有资源变更且未附带项目声明时，只替换本地 `interface.json` 的顶层版本值，保留注释和其他字段。
- 增量与全量共用差异快照和恢复流程。摘要错误、清单与文件不符、触及受保护路径、客户端身份变化均会中止，不会重新申请链接或改源重试。详见 [MirrorChyan 增量协议](https://github.com/MirrorChyan/docs/blob/main/Incremental.md)。

### CDK 的验证和保存

按 `5` 输入 CDK，星号和计数显示输入进度。支持方向键、退格、Delete 和 Esc。回车后先匿名获取最新标签，再带 CDK 按该标签查询。`C` 和 `cdk check` 采用同样的查询方式。若两次请求之间恰逢发版，仍可能返回下载地址并扣次。接口没有提供有效期时显示「未知」。验证失败或已过期时保留原凭据。

Windows 菜单会自动保存通过验证的手动输入。每次保存都会生成新的 AES-256-GCM 密钥和随机数。恢复 CDK 需要同时取得以下两份数据。

| 位置 | 保存内容 |
| --- | --- |
| 项目目录 `.mpcua/cdk.dat` | CDK 密文、随机数、认证标签和记录索引，按 Windows 用户、安装目录、项目 ID 和 RID 区分 |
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

新安装使用项目下的 `.mpcua/` 保存设置、清单、事务和一版回滚备份。只读命令仍可读取旧目录 `.maa-updater/`。首次无未完成事务的写入会在独占锁下迁移整个目录，保留文件内容和 CDK 密文字节。旧目录存在未完成事务时，安装或回滚先在旧目录恢复。两个状态目录同时存在或目录归属无法确认时停止，避免覆盖记录。

全量包会先独立校验，再比较完整发行清单与本地文件。内容未变的文件不进入快照，过期文件仅在仍与旧清单摘要相符时移除。`config/`、日志和调试文件默认保留。用户自行添加、替换或无法确认归属的 CLI 及其专用文件会受到保护。新包覆盖受保护路径时停止安装。首次切换客户端，或首次需要替换无法确认归属的纯 PiCLI 程序时，会额外下载并核验当前版本的 GitHub 原版整包，只接管与原包一致的文件。无法核实时保留原安装和备份。切换目标是另一客户端时必须在 TUI 手动选择并确认，配置兼容性由用户确认。

更新和回滚使用同一事务记录。写入前保存将变化的文件及配置，安装失败会恢复原文件。进程中断后，后续安装或回滚会先恢复未完成事务。离线回滚默认保留当前配置，`--restore-config` 会恢复备份时整份配置并移除之后新增的配置文件。每次成功操作只保留操作前的一版，不能替代长期备份。

本地清单可确认原客户端身份且入口或受管运行库缺失、损坏时，可用 TUI 的 `F` 或 `update --repair --yes` 下载同版本 GitHub 全量包修复。修复不会切换客户端，也不会替换上一版健康回滚备份。

## 自动化

`--json` 模式的标准输出只有一个 JSON 对象。`info` 和 `check` 提供 `client`、`architecture`、`selection`、`reason`、`protected_paths` 和 `pending`。失败时读取 `error.category`、`error.code`、`error.message`、`error.http_status`、`error.business_code` 和 `error.retry_after`（秒）。可选值缺失时为 `null`。脚本请单独处理 `check` 的退出码 `10`。

| 退出码 | 含义 |
| --- | --- |
| 0 | 操作成功或无需更新 |
| 1 / 2 / 3 | 运行错误 / 参数或授权缺失 / 项目识别失败 |
| 4 / 5 / 6 | 更新源不可用 / 选包失败或歧义 / 下载失败 |
| 7 / 8 / 9 | 校验失败 / 安装失败或占用 / 回滚失败或无备份 |
| 10 / 11 / 130 | 发现新版本 / CDK 错误 / 用户中断 |

增量和全量安装结果可通过 `update --json --yes` 中的 `update_type` 和 `incremental_from` 区分。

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
