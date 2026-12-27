# Xero Ops 快速上手

Xero Ops 把项目规划、GitHub 关联看板和发布验收放进一个自托管工作区。网页和 CLI 共享项目数据。编辑计划只写入 Ops，GitHub 仓库和工作流保持只读。

## 0.2 的三个视图

- [项目规划](planning.md)支持新建项目、任务、里程碑、前置依赖与进度。拖动甘特条后先预览再保存，虚线表示日期待确认。选择「全部」查看完整时间范围。归档保留历史。
- [关联看板](board.png)同时显示 Issue、PR 与计划状态。可按项目、计划、编号和关联情况筛选，直接绑定已有任务或创建新任务。GitHub 明确的关闭关系采用带日期的凭据。文本及文档引用只提供线索。PR 合并后，Issue 和计划仍保留各自状态。
- [发布验收](dashboard.png)用指定提交、工作流结果与人工记录判断发布条件。勾选计划不会替代发布证据。

![项目时间线示例](planning.png)

## 成员登录和 CLI

团队部署建议使用 [GitHub App 登录](github.md)。保留现有回调，新增 `https://ops.example.org/auth/github/callback` 并换成自己的域名。参照 [示例](../examples/github.toml) 配置 Client ID、单独保存的 Client secret、组织名称与数字 ID。启动参数用 `--github-config` 替换 `--password-file`，并配置相同的 HTTPS `--origin`。只有任一允许组织的有效成员能登录。成员在登录时核验，会话最长一小时，所有成员都可以编辑整个工作区。

授权页显示的是请求授权的应用名。请在 GitHub 账号选择器里使用加入组织的个人账号。Ops 先核对有效成员列表。列表完整返回却没有匹配项、且没有冲突时，再核对 GitHub 的公开成员记录，并重新验证个人账号数字 ID。组织名和组织 ID 必须同时匹配。私密成员关系仍需应用有权读取。如果遇到拒绝，先确认账号和邀请状态，再由组织管理员核对安装权限。

~~~sh
xero-ops login --server https://ops.example.org --open
xero-ops board Nilix --number 456
xero-ops plan gantt Nilix --weeks 16
xero-ops project add "示例项目"
xero-ops draft examples/roadmap.md --section Packages --table
xero-ops plan import "示例项目" examples/roadmap.md --section "Next milestone"
~~~

只将配对码输入你自己发起登录的 Ops 页面。预览完成后，追加 `--apply --revision N` 提交，N 换成预览打印的版本。可以用 `--github 42,56` 关联同一仓库的编号。用 `--prompt` 为自己的工具生成输入，`--from-json` 导入整理后的数组。服务端无需模型接口。详见[命令、格式与恢复方法](planning.md)。

正式工作区默认写入 `data/workspace.json`。同一时间只允许一个写入进程。建议将工作区和发布配置分开备份。默认每 30 分钟采集公开 Issue 和 PR，每库最多覆盖 200 个开放项及最近更新的 100 个关闭项。显式关闭关系的导出时间另行显示，可通过 [导出工具](../scripts/export-links.py) 更新。

## 三种运行方式

从仓库根目录使用当前稳定版 Rust。首次编译需要获取依赖。

~~~sh
cargo build --release --locked
./target/release/xero-ops demo
./target/release/xero-ops check --config examples/projects.toml
~~~

第一条运行命令回放历史公开记录和模拟服务记录。第二条在线读取 Nilix 和 zpdf。退出码 0 表示所选必需项通过，1 表示有明确失败，2 表示待核或输入错误。回放演示只检验能否生成报告。

本机试用可选择单账号模式。先在本机生成专用的长随机口令。服务只监听本机回环地址，默认用户名是 ops。

~~~sh
mkdir -p secrets
(umask 077 && set -C && openssl rand -hex 32 > secrets/password)
./target/release/xero-ops serve --config examples/projects.toml --password-file secrets/password
~~~

打开 [登录页](http://127.0.0.1:9843/login)，输入 `ops` 和生成的口令。启用 JavaScript 和 Cookie 后可使用中英文界面、切换密码显示和从右上角退出。访问 `/#Xero-Team/zpdf` 这类项目链接时，登录完成会直接回到该项目。

![Xero Ops 登录页](login.png)

### 本地账号模式和升级

- 保留原来的用户名和密码文件。网页和 API 均改用会话，旧的 HTTP Basic 请求需要迁移。会话最长 12 小时，服务重启后需要重新登录。退出会同步到同一浏览器和站点的其他看板标签页。
- 默认接受本机 `127.0.0.1` 和 `localhost` 以及服务实际端口。使用 SSH 转发到其他端口时，增加对应的参数，例如 `--origin http://127.0.0.1:19843`。多个入口可重复指定。
- 远程访问使用加密通道。推荐使用独立 HTTPS 域名，在代理转发时保留原始 Host，并为服务增加 `--origin https://ops.example.org`。这个参数只登记允许访问的地址，证书和 TLS 由反向代理处理。不要直接将 HTTP 端口暴露在公网。
- 未登录时看板会跳转至 `/login`，报告、下载和健康检查返回 401。脚本可使用[会话接口](configuration.md#sign-in-and-proxy-configuration)或直接运行 `xero-ops check`。

## 如何解读结果

- Nilix 的主分支 CI 只作参考。未在 `[candidates]` 指定完整 SHA 时，候选提交及对应的人工复核保持待核。夜测和周测只计定时运行，按 UTC 统计，默认目标为连续 14 晚和 4 周。
- zpdf 的两项检查绑定同一个主分支提交。将两条工作流均设为必需是本项目的示例规则。
- 点击项目卡片切换，在每行展开原始证据。网页每两分钟重新读取报告，GitHub 后台默认每 30 分钟采集一次。报告中的采集失败与工作流失败分开显示。
- 服务是否响应、备份是否新鲜、最近一次恢复是否成功分别判断。可以借助自定义 [服务规则](../examples/self-hosted.toml) 和 [回执](../examples/receipts.json) 接入。人工记录仅能用于配置允许的项目，不能替换自动测试。
- 单账号也能编辑工作区。服务端缓存和导出的报告应按访问范围保管。

详见 [配置参考](configuration.md) 和 [Linux 用户服务模板](../deploy/xero-ops.service)。
