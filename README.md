# PumpTrace

<p align="center">
  <img src="assets/icon.png" width="256" height="256" alt="PumpTrace 图标，橙色像素南瓜上的放大镜与回滚时钟">
</p>

PumpTrace 是为 Pumpkin 编写的方块与物品审计插件。
管理员可以追查玩家的放置、破坏、容器存取、丢弃、拾取和死亡掉落，追踪方块掉落、地面物品合并与漏斗吸取，也能定位爆炸、活塞伸缩及自然变化，预览回滚并按批次恢复。

所有命令从 `/pt` 进入，完整别名为 `/pumptrace`。使用 `/pt help` 查看示例。

默认使用内置 **SQLite**，数据库在 `plugins/data/PumpTrace/history.sqlite3`。
也可选择 **MySQL** 或 **PostgreSQL**，详见[数据库配置](docs/DATABASES.md)。

[背包管理与搜索](docs/USAGE.md#背包管理)也使用同一套命令。游戏内用 `/pt oi Alex` 查看背包、`/pt oe Alex` 查看末影箱、`/pt si diamond 16` 搜索物品、`/pt lookup a:manage` 查询管理记录。只读窗口用于查看，编辑需要单独授权。

插件默认跟随每位玩家的客户端语言，控制台默认使用简体中文，可在 `lang/fallbacks.toml` 中设置 `default`。
可在 `plugins/data/PumpTrace/lang/` 添加或覆盖[语言包与命令配色](docs/TRANSLATIONS.md)，再执行 `/pt reload`。
查询同时显示原版物品译名和原始 ID，筛选仍用 `i:diamond` 等注册名。

## 安装

使用支持 `pumpkin:plugin@0.2.0` 和 WASI 0.3 的 Pumpkin。

1. 把 `PumpTrace.wasm` 放入服务器的 `plugins/`。首次安装使用独立的插件数据目录。SQLite 会自动建库，MySQL 和 PostgreSQL 需先准备专用空库。
2. 在 `pumpkin.toml` 中给 PumpTrace 授权。以下配置用于你信任的本地未签名构建。已有对应配置节时修改该节。

   ```toml
   [plugins.overrides.PumpTrace]
   enabled = true
   allow_unsigned = true
   allowed_permissions = ["fs.read.data", "fs.write.data", "http.outbound", "network.dns", "network.tcp.connect", "network.udp.bind"]
   ```

   插件声明固定的权限集合:
   
   HTTP 用于下载 Mojang 原版语言资源，DNS 和出站 TCP 用于远程数据库。所有后端都要授予声明中的 `network.udp.bind`。只有 SQLite 会绑定本机回环地址上的 UDP 端口来独占数据目录，不发送数据报。
   离线环境可在首次启动前复制本项目的 `config.toml` 到插件数据目录，将 `download_translations` 设为 `false`。

4. **要自动修复转移期间被截断的玩家存档**，把 `dist/check-player-saves.py` 放在服务端工作目录。保持玩家数据保存开启，在每次冷启动和崩溃重启时先运行预检。例如在 Linux 启动脚本中使用以下命令，按实际路径替换可执行文件名。脚本仅依赖 Python 3.8 及以上版本的标准库。

   ```sh
   python3 ./check-player-saves.py --world world && exec ./pumpkin
   ```

   `--world` 指向包含 `players/data/` 的世界目录。仅在停服后、启动前执行。预检只读取检查点中列出的玩家文件，只向插件数据目录写入判定结果。直接启动 Wasm 仍能核对转移凭据，但无法仅凭空背包判断存档是否截断。详见[恢复范围和边界](docs/USAGE.md#跨玩家转移与崩溃恢复)。

5. 启动后，在控制台输入 `pt status`，核对数据库、历史记录、待核对和等待上线的操作及本次丢失数。用 `pt consumer` 检查积压、磁盘暂存、写入失败次数和最慢批次耗时。
6. 检查 `plugins/data/PumpTrace/config.toml`，按需调整默认开启的 `log_chat`、`log_commands` 和 `log_signs`，再执行 `pt reload`。
7. 在游戏中放一个石块，稍等片刻后输入 `/pt inspect`，左击石块应看到放置者且石块仍在。再次输入同一命令退出检查模式。

插件在提交历史前尝试将当前批次暂存到 `plugins/data/PumpTrace/pending/`。断连时也会暂存退出快照。恢复时只补写原库的历史和快照，不会重跑原命令。
独立的[跨玩家转移](docs/USAGE.md#跨玩家转移与崩溃恢复)按持久化决定与槽位凭据核对结算。出现待核对提示时先检查实际槽位，避免重复发放。详见[写入与故障恢复](docs/DATABASES.md#写入与故障恢复)。

## 执行回滚

假设 Alex 刚在附近拆掉了一面墙。管理员站在现场执行下列命令。

| 命令 | 结果 |
| --- | --- |
| `/pt lookup u:Alex t:30m r:12 a:break` | 查询半小时内球形半径 12 格内的破坏记录 |
| `/pt rollback u:Alex t:30m r:12 a:break #preview` | 仅向自己显示临时方块，列出将修改的位置数、部分前后状态、跳过数量和个人确认码 |
| `/pt apply <确认码>` | 用提示中的实际确认码执行，记下回滚批次号 |
| `/pt batches` | 查看最近的批次、操作者、完成数和待核对数 |
| `/pt restore 1` | 预览撤销第 1 批回滚，按实际批次号替换 1 |
| `/pt apply <新确认码>` | 恢复这一批已回滚的记录 |

预览不会修改世界。确认码默认 60 秒有效，仅限发起人使用一次。执行前可以用 `/pt cancel` 取消。建议先在世界副本上演练。

## 按变动类型排查

| 要排查的情况 | 游戏内命令 |
| --- | --- |
| Alex 在附近箱子存取钻石 | `/pt lookup a:container u:Alex i:diamond b:chest t:1h r:16` |
| Alex 背包中的物品变化 | `/pt lookup a:inventory u:Alex t:1h r:16` |
| Alex 在附近丢出的钻石 | `/pt lookup a:drop u:Alex i:diamond t:10m r:16` |
| Steve 捡起的钻石 | `/pt lookup a:pickup u:Steve i:diamond t:10m r:16` |
| Alex 死亡时掉落的整批物品 | `/pt lookup a:death u:Alex t:10m r:16` |
| 两堆钻石合并，共转移几颗 | `/pt lookup a:merge i:diamond t:10m r:16 #summary` |
| 方块漏斗从地面吸走的物品 | `/pt lookup a:hopper t:10m r:16` |
| 写过“商店”开头文字的告示牌 | `/pt lookup a:sign f:商店 r:16` |
| 漏斗两端的物品移动 | `/pt lookup a:container u:#hopper t:10m r:8` |
| 黏性活塞伸缩及候选位置 | `/pt lookup a:piston u:#piston b:sticky_piston t:10m r:16` |
| 爆炸破坏的方块 | `/pt lookup a:explosion t:5m r:12` |
| 熔岩和水接触生成的黑曜石 | `/pt lookup a:natural u:#form b:obsidian t:10m r:12` |

用 `/pt near` 查附近 5 格，`/pt page 2` 翻页，`/pt tp 42` 前往记录 42 附近。管理员可用 `/pt undo` 预览撤销个人最近一次成功操作。聊天、命令和告示牌另需 `PumpTrace:command.sensitive` 权限。

所有回滚都需要时间和范围。除爆炸、自然变化、合并、漏斗吸取外还需指定 `u:`。省略 `a:` 的回滚只处理玩家放置和破坏。审计类记录只供查询，告示牌文字可单独回滚。

### 死亡掉落被合并后吸入漏斗

先暂停漏斗和下游转运，等玩家重生。按事件发生的逆序逐步预览。每一步都要用 `/pt apply <确认码>` 确认成功后再继续，并记下批次号。

```text
/pt rollback a:hopper t:5m r:8 i:diamond
/pt rollback a:merge t:5m r:8 i:diamond
/pt rollback a:death u:Alex t:5m r:8
```

恢复时依次选择死亡、合并、吸取对应的回滚批次，执行 `/pt restore <批次号>` 并逐步确认。重建的掉落物沿用原 UUID，200 个游戏刻内阻止玩家拾取、再次合并和方块漏斗吸取。

**物品转移按整笔处理。** 从任意一侧筛中记录，预览都会包括关联槽位。让在线玩家关闭界面，保持相关区块加载，暂停漏斗。掉落物按实体 UUID、物品组件和数量核对。若 Steve 已经捡走 Alex 丢出的钻石，先回滚 Steve 的拾取，确认钻石回到地面，再回滚 Alex 的丢弃。无法唯一匹配掉落物、物品净减少却查不到去向的记录只供查询，避免直接补发。

**离线玩家可以排队回滚和恢复。** 仍用同一组命令。确认后数据库保存整批记录，等待对应 UUID 上线，届时复核背包、容器和地面物品。等待期间各处物品保持原样。用 `/pt batches` 查看进度，或对仍在排队的批次执行 `/pt restore <批次号>` 并确认取消。

**挖掘后回滚会先收回原掉落物。** 挖掉黏土后，回滚需要那一堆原始黏土球。有人拾取时，先回滚拾取，再回滚破坏。恢复时按相反顺序操作。爆炸和自然破坏产生的可配对掉落同样处理。缺少原实体、数量或组件不符、多个位置共用一堆掉落且归属不清时，会跳过相关方块。

**空容器可以随方块复原。** 支持无附加数据的单箱、单个陷阱箱和关闭的木桶。放入物品后，即使已拿到确认码，插件也会拒绝移除容器。原容器内的存取另用 `a:container` 回滚。告示牌仍按整牌快照复原。活塞目前只供查询。

其他文档：[命令与权限](docs/USAGE.md) · [功能范围](docs/FEATURES.md) · [数据库与恢复](docs/DATABASES.md) · [语言与配色](docs/TRANSLATIONS.md)

## 构建

每次分支推送会生成 Nightly 预发布版。正式版从默认分支手动运行 `Releases`，按需勾选上传 Pumpkin Market。GitHub 附件为 `PumpTrace.wasm` 和 `SHA256SUMS`。需要存档预检工具时，从对应版本的源代码中取 `tools/check-player-saves.py`。

本地工具链为 Rust 1.100.1、WASI SDK 34、wasm-tools 1.264.0、Bash、jq、awk 和 GNU coreutils。`Cargo.lock` 将 SDK 固定为 [pumpkin-plugin-api 0.3.0+26.4-26.70](https://crates.io/crates/pumpkin-plugin-api/0.3.0+26.4-26.70)。在项目根目录运行下列命令，将 SDK 路径替换为本机安装目录。

```sh
export RUSTUP_TOOLCHAIN=1.100.1
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --component rustfmt,clippy --target wasm32-wasip3
export WASI_SDK_PATH="$HOME/wasi-sdk-34.0"
cargo fmt --all --check
cargo clippy --locked --workspace --target "$(rustc --print host-tuple)" --all-targets --all-features -- -D warnings
cargo test --locked --workspace --target "$(rustc --print host-tuple)"
./build.sh
```

脚本先在本机运行语言包测试，再使用与 CI 相同的入口构建并校验 Wasm。发布附件生成在 `target/release-assets/`。本地 `dist/` 还包含存档预检工具、许可证和来源声明，运行 `(cd dist && sha256sum -c SHA256SUMS)` 可校验全部文件。

功能设计参考 [CoreProtect](https://github.com/PlayPro/CoreProtect/tree/060d4dae98577a03ca1fbe612376902d6dee4938) 的检查、筛选与回滚流程。PumpTrace 独立实现了事件采集、数据表和按批次恢复。

远程数据库驱动改编自 PumpSync。发布组件时附带 [Apache 2.0 许可证](crates/pumptrace-storage/LICENSE)和[来源声明](crates/pumptrace-storage/NOTICE)。
