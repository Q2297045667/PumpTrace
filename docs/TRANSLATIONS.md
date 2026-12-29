# 语言包、命令配色与原版物品名

## 添加或修改提示

首次启动会在 `plugins/data/PumpTrace/lang/` 补齐缺少的 [zh_cn.json](../assets/lang/zh_cn.json)、[en_us.json](../assets/lang/en_us.json) 和 [fallbacks.toml](../assets/lang/fallbacks.toml)。已有文件不会被覆盖。只需保留希望自行维护的键，其余键会继续使用插件内置译文。

例如，新建 `plugins/data/PumpTrace/lang/fr.json`，保存为 UTF-8。

```json
{
  "empty": "Aucun résultat.",
  "inventory.done": "[P]&{success}Inventaire de {name} actualisé.",
  "inventory.on": "[P]&{primary}/pt {mode} &ractivé. <lang:key.sneak> · <keybind:key.sneak>"
}
```

执行 `/pt reload`（默认 OP 3）后，法语玩家可用 `/pt sc on` 查看提示。玩家切换客户端语言后，下一次发出的回复、查询结果和延迟通知会采用新语言。控制台使用服务端默认语言。已打开的窗口需要重新打开才能更新标题，命令注册描述在插件启动时确定。

- 重载成功会报告已加载的语言数量。删除一条覆盖或整个自定义文件再重载，即可恢复对应的内置译文或回退结果。
- 所有配置和译文校验通过后一起生效。错误的 JSON、重复的语言或消息键、参数不匹配、未知主题色、指向缺失语言包的规则都会使重载失败。此时仍使用上一次成功加载的内容，可在服务器日志查看原因。
- 只有安装和显式重载会读取插件语言文件。重载不会重新连接数据库或启动下载。修改数据库连接或 `download_translations` 后需重启插件。

## 语言回退

在 `lang/fallbacks.toml` 中用 `default` 指定控制台和客户端的回退语言。此项必填，值须对应已安装的语言包。默认配置如下。

```toml
default = "zh_cn"
client_language = true
prefix = "&7[&{brand}PumpTrace&7] &r"

[families]
en = "en_us"
zh = "zh_cn"

[colors]
brand = "6"
primary = "b"
secondary = "7"
success = "a"
warning = "6"
error = "c"
```

语言文件名忽略大小写，连字符和下划线等价。`fr-CA.json` 和 `fr_ca.json` 只能保留一个。查找按**每条消息**独立执行，先看当前语言的本地覆盖，再看同一语言的内置文本，缺失时才继续回退。

例如，客户端为 `fr_CA` 时，依次尝试 `fr_ca`、`fr`、`[families]` 为 `fr` 指定的语言（如有）、服务端默认语言和 `en_us`。全部缺失时显示消息键。语种映射只展开一次。自定义规则文件中需要保留想继续使用的 `en`、`zh` 映射，主题色则可只改一项。

设为 `client_language = false` 时，所有玩家都沿用控制台的选择，从服务端默认语言开始查找。

## 译文格式

| 写法 | 效果 |
| --- | --- |
| `{name}` | 保留英语模板的参数名和大小写，可调整顺序或重复使用。参数值始终按字面显示 |
| `[P]` | 展开为配置的 `prefix`。前缀可用颜色，不接受消息参数 |
| `&{primary}`、`&a`、`&#12AB34`、`&r` | 分别使用主题色、原版色、RGB 色和重置颜色 |
| `<lang:key.sneak>`、`<keybind:key.sneak>` | 由客户端显示潜行的原版译名及当前绑定的按键 |

普通消息保留自动配色。包含格式标记的整条消息由模板控制颜色。嵌入另一条消息的动作名等短标签和命令注册描述仅使用纯文本，建议把格式写到外层模板。

最多加载 256 种语言。单个语言文件或规则文件最多 256 KiB，总计最多 8 MiB。每份 JSON 最多 4096 个键，键名最长 128 字节。前缀最多 128 字节。单条消息展开前后均限 16 KiB，最多 32 个参数位置，参数和格式标记合计最多 128 个。编译后的模板内容与标记共限 16 MiB。开发时可向 `assets/lang/` 添加随插件分发的 JSON，构建时会自动发现并打包。

## 查询时看到的内容

`/pt lookup`、`#summary`、检查模式、回滚与恢复预览、背包槽位详情都保留用于筛选的注册名。简体中文客户端可看到 `钻石 (minecraft:diamond) ×3`，英语客户端可看到 `Diamond (minecraft:diamond) ×3`。查询仍使用 `/pt lookup i:diamond` 或完整 ID。未知物品和其他命名空间的 ID 按原文显示。

插件根据 Pumpkin 的物品名组件和方块翻译键区分同名对象。例如，`minecraft:wheat` 在背包里是“小麦”，在地里是“小麦植株”。翻译只影响显示，历史记录和回滚匹配仍使用原始数据。

| 颜色 | 常见用途 |
| --- | --- |
| 青色、绿色 | 命令名、子命令、筛选参数、数量、变化箭头和成功消息 |
| 黄色、金色 | 数字、记录编号、确认提示及需要核对的操作 |
| 灰色 | 括号内的注册名和分隔符 |
| 红色 | 操作失败、权限不足 |

聊天、命令记录和告示牌内容都作为纯文本传给 Pumpkin。上表适用于自动配色，每行最多分成 32 个颜色片段，超出后沿用该行的基础色。控制台是否呈现颜色取决于终端和服务器设置。

## Mojang 物品名与缓存

在 `plugins/data/PumpTrace/config.toml` 的 `[database]` 节之前设置以下选项。

```toml
download_translations = true
```

- 原版名称按上面的回退顺序选择第一个支持的词典。默认情况下，简体中文使用 `zh_cn`，繁体中文使用 `zh_tw` 或 `zh_hk`。命令提示和物品名可使用不同的语言，例如繁体中文物品名搭配简体中文命令提示。
- 英语客户端使用内置的美国英语名称。原版英语随客户端分发，插件无需下载整个客户端。
- 新增插件语言包不会触发额外下载。例如安装 `fr.json` 后，法语客户端会看到法语提示，物品名仍按可用词典回退。
- 修改 `download_translations` 后需要重启插件。关闭下载仍会读取已有的有效缓存。首次启动、缺少网络权限、连接超时或校验失败时，插件仍可使用内置简体中文和英语，繁体中文缺失时回退到简体中文。

启用下载时，在 Pumpkin 对 PumpTrace 的授权中加入 `http.outbound`，保留数据目录读写权限。插件在启动时检查 `plugins/data/PumpTrace/mojang/26.4.1/` 内的三个中文 JSON 文件，只在服务器版本与内置索引一致时使用该缓存。插件在注册游戏事件前，从 `https://resources.download.minecraft.net/` 并发下载缺失或损坏的文件。整批下载共用 5 秒的等待时限。超时后保留已经校验成功的词典，其余使用内置译名，下次启动时重试。

插件按 Mojang 资源索引中的文件大小限制读取量并校验 SHA-1。通过校验后才会替换对应缓存文件。查询使用内存中的名称表，不发起下载。需要重新下载时，可在停服后删除对应的缓存文件，再启动服务器。手动修改缓存会导致校验失败。

## 更新目标游戏版本

仅在更新 Pumpkin 依赖时需要刷新仓库内的资源。使用 Python 3 和对应 Pumpkin 源码中的 `assets/`，在 PumpTrace 目录运行以下命令。示例假定两个项目位于同一工作区的 `Plugin/PumpTrace` 和 `Pumpkin`。

```sh
python3 tools/update-materials.py ../../Pumpkin/assets
```

生成器从本地 `game_version.json` 确定版本，依次读取 [Mojang 版本清单](https://piston-meta.mojang.com/mc/game/version_manifest_v2.json)、版本详情及资源索引。它将三种中文资源的大小和摘要写入 `assets/materials/mojang.json`，并依据 `items.json`、`blocks.json`、`en_us_java.json` 和校验过的简体中文资源生成 `assets/materials/vanilla.tsv`。核对这两个文件的变更后重新运行 `./build.sh`。普通构建无须下载语言包。
