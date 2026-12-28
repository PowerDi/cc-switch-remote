# CC Switch Remote 4.0.63 Remote r1（合并候选）

> 当前为合并候选，尚未发布；`releaseReady` 保持 `false`。

## 变更概览

- 以官方 `v4.0.63`（`8bd49eb5993e3e291353d111dc171e35b515ff4c`）为正式基线合并。
- 保留 CC Switch Remote 的品牌、Tauri 标识、更新地址、公钥、远程 Helper、数据目录隔离与 Linux/Windows 发布配置。
- 合并上游工具环境、模型定价、用量、Codex/Claude 配置和表单校验更新。
- Skills 页面接入上游的缺失文件记录清理和所选 Skills 按需检查更新；远端通过 `skills-missing` / `skills-selected-update` Helper 能力启用，旧 Helper 隐藏相关入口。
- 远端九款配置型应用仍只开放 `provider-config-v4` 能力；不因此开放官方账号登录、路由接管或桌面程序操作。
- 供应商表单会标出必填项并定位到首个错误。远端编辑保留已存密钥，Pi / OMP 依据所选主机的启用状态锁定标识。已绑定的 Codex 官方卡不再提供改绑入口。
- 授权中心遵循分区排序与隐藏设置；远端供应商变更不会触发本机桌面程序重启提示。
- 远程 provider、MCP、Skills、定价和设置读写继续按选定主机与连接代次隔离。

## 验证状态

- Helper `cargo check`：通过。
- Desktop `cargo check`：通过。
- CLI 定向 Rust 测试：56 项通过，含隔离目录中的 Skills 新命令验证。另有恢复模式更新命令及开发目录隔离测试通过。
- `pnpm typecheck`：通过。
- Vitest 定向回归：应用页、工具管理、Skills、供应商表单、授权中心、侧栏状态、更新与远程边界相关用例通过；未运行全量套件。
- 实机安装、旧版本升级和正式发布链验证：尚未执行。

<!-- manual-client-reinstall -->
<!-- manual-migration-approved -->
<!-- contract-reviewed -->
<!-- real-install-not-performed -->
