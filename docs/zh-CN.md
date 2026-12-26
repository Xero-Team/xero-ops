# Xero Ops 快速上手

一个自托管、只读的发布验收工具。首版用同一套规则生成终端报告、JSON 和中英文网页。默认不执行工作流、不合并、不写 GitHub，也不需要安装机器人。

## 三种运行方式

从仓库根目录使用当前稳定版 Rust。首次编译需要获取依赖。

~~~sh
cargo build --release --locked
./target/release/xero-ops demo
./target/release/xero-ops check --config examples/projects.toml
~~~

第一条运行命令回放历史公开记录和模拟服务记录。第二条在线读取 Nilix 和 zpdf。退出码 0 表示所选必需项通过，1 表示有明确失败，2 表示待核或输入错误。回放演示只检验能否生成报告。

启动网页时，先在本机生成专用的长随机口令。服务只监听本机回环地址，默认用户名是 ops。

~~~sh
mkdir -p secrets
(umask 077 && set -C && openssl rand -hex 32 > secrets/password)
./target/release/xero-ops serve --config examples/projects.toml --password-file secrets/password
~~~

打开 [登录页](http://127.0.0.1:9843/login)，输入 `ops` 和生成的口令。启用 JavaScript 和 Cookie 后可使用中英文界面、切换密码显示和从右上角退出。访问 `/#Xero-Team/zpdf` 这类项目链接时，登录完成会直接回到该项目。

![Xero Ops 登录页](login.png)

### 从 0.1.0 升级

- 保留原来的用户名和密码文件。网页和 API 均改用会话，旧的 HTTP Basic 请求需要迁移。会话最长 12 小时，服务重启后需要重新登录。退出会同步到同一浏览器和站点的其他看板标签页。
- 默认接受本机 `127.0.0.1` 和 `localhost` 以及服务实际端口。使用 SSH 转发到其他端口时，增加对应的参数，例如 `--origin http://127.0.0.1:19843`。多个入口可重复指定。
- 远程访问使用加密通道。推荐使用独立 HTTPS 域名，在代理转发时保留原始 Host，并为服务增加 `--origin https://ops.example.org`。这个参数只登记允许访问的地址，证书和 TLS 由反向代理处理。不要直接将 HTTP 端口暴露在公网。
- 未登录时看板会跳转至 `/login`，报告、下载和健康检查返回 401。脚本可使用[会话接口](configuration.md#sign-in-and-proxy-configuration)或直接运行 `xero-ops check`。

## 如何解读结果

- Nilix 的主分支 CI 只作参考。未在 `[candidates]` 指定完整 SHA 时，候选提交及对应的人工复核保持待核。夜测和周测只计定时运行，按 UTC 统计，默认目标为连续 14 晚和 4 周。
- zpdf 的两项检查绑定同一个主分支提交。将两条工作流均设为必需是本项目的示例规则。
- 点击项目卡片切换，在每行展开原始证据。网页每两分钟重新读取报告，GitHub 后台默认每 30 分钟采集一次。报告中的采集失败与工作流失败分开显示。
- 服务是否响应、备份是否新鲜、最近一次恢复是否成功分别判断。可以借助自定义 [服务规则](../examples/self-hosted.toml) 和 [回执](../examples/receipts.json) 接入。人工记录仅能用于配置允许的项目，不能替换自动测试。
- 单账号只读认证适合小团队内部部署。服务端缓存和导出的报告应按访问范围保管。

详见 [配置参考](configuration.md) 和 [Linux 用户服务模板](../deploy/xero-ops.service)。
