# Welkin 主题系统与主题包开发指南

> 本文档面向两类读者：
>
> - **用户**：想更换外观、安装第三方主题包。
> - **主题 / 应用开发者**：想制作主题包，或为 Welkin 增加新的主题令牌。

相关源码：

| 文件 | 作用 |
| --- | --- |
| `src/style.css` | 令牌定义、浅色 / 暗色配色、Tailwind 映射 |
| `src/lib/theme.ts` | 主题模型、令牌白名单、清单解析与校验、应用到文档 |
| `src/lib/themePack.ts` | 从 `.json` / `.zip` 读取主题包 |
| `src/lib/lyricsHtml.ts` | 单文件 HTML 歌词页的沙箱桥接与文档构建 |
| `src/lib/themeDev.ts` | 开发模式下的主题包热重载：目录扫描、轮询与状态 |
| `src/lib/developerMode.ts` | 开发构建中的「开发者模式」开关与本地持久化 |
| `vite.config.ts` | 开发服务器提供的主题目录扫描与热重载端点 |
| `src/stores/theme.ts` | 当前模式、强调色、已安装主题包与持久化 |
| `src/views/HtmlLyricsView.vue` | 在沙箱 iframe 中渲染主题包自带的歌词页 |
| `src/views/ThemesView.vue` | 主题管理页面 |
| `src/App.vue` | 主题管理页路由、返回逻辑与全局挂载 |
| `src/components/SoundSettings.vue` | 声音设置中的主题入口 |
| `src/views/SettingsView.vue` | 设置 → 外观中的主题入口 |
| `src/i18n.ts` | 主题相关中英文文案 |

---

## 1. 设计目标

Welkin 的主题系统遵循以下原则：

1. **组件不写死颜色**：界面颜色一律来自 CSS 令牌，方便统一换肤。
2. **令牌分层**：语义令牌可以被主题包覆盖；组件令牌由语义令牌派生，不允许主题包直接改写。
3. **强调色归用户所有，主题包可提供变体**：浅色 / 暗色与强调色是每台设备的偏好。主题包可以声明自己的主题色变体，但选择权仍在用户；切回内置主题时恢复用户原先的内置强调色。
4. **主题包按设备保存**：主题不会写入跨设备同步的 profile，避免一台设备的外观影响另一台。
5. **受控逃生口**：主题包可以携带自定义 CSS，并可用单文件 HTML 替换全屏歌词页；安装前必须展示作者信息、脚本执行说明与安全警告，并由用户明确确认。
6. **向后兼容**：继续使用 `welkin-theme`、`welkin-accent` 两个旧存储键，旧版本留下的设置可以无缝读取。

---

## 2. 用户快速开始

### 2.1 打开主题管理

有两个入口：

- **设置 → 外观 → 管理主题**
- **声音设置**右上角的调色板按钮

### 2.2 选择内置外观

主题管理页顶部提供：

- 浅色 / 暗色切换
- 六种强调色：琥珀、橙、青、赤、绿、蓝

这些选择会立即生效，并按设备保存。

### 2.3 安装主题包

点击 **安装主题包**，选择一个 `.json` 或 `.zip` 文件。安装前会弹出确认框，展示：

- 主题名称、作者、版本与类别
- 描述与主页（如果有）
- 主题色变体数量
- 是否包含自定义 CSS
- 是否包含自定义歌词页（`lyrics.html`）
- 安全警告

只有点击 **我已了解风险，安装** 后才会真正写入。安装完成后默认立即启用。

### 2.4 启用与删除

- 点击主题卡片上的 **应用** 启用某个主题包。
- 点击内置主题卡片上的 **应用** 回到默认外观。
- 点击垃圾桶按钮并确认，可以删除主题包。若删除的是当前主题，会自动回到内置外观。

---

## 3. 主题模型

一个外观由三部分组成：

```ts
interface ThemeAppearance {
  mode: "light" | "dark";                   // 界面亮度
  accent: Accent;                           // 内置强调色；主题包声明变体时作为回退
  theme?: ThemeManifest | null;             // 当前主题包，null 表示内置主题
  accentDefinition?: ThemeAccentDefinition | null; // 主题包声明的当前主题色变体
}
```

### 3.1 生效顺序

1. `:root` 与 `.dark` 提供内置语义令牌。
2. 主题包的 `variants` 令牌以 **内联自定义属性** 写到 `<html>` 上，优先级高于内置样式。
3. 如果主题包声明了 `accents`，用户选择的变体会把 `--accent` / `--accent-fg`（以及该变体声明的其它令牌）内联写入 `<html>`，同样优先于内置规则。
4. 没有主题包变体时，强调色由 `html[data-accent="..."]` 规则提供。
5. 组件令牌与媒体令牌从语义令牌派生，自动跟随主题包变化。

### 3.2 状态标记

应用外观时会设置：

| 标记 | 示例 | 含义 |
| --- | --- | --- |
| `html.dark` | 有 / 无 | 暗色模式 |
| `html[data-accent]` | `data-accent="cyan"` | 当前内置强调色；主题包变体会以内联 `--accent` 覆盖显示值 |
| `html[data-theme]` | `data-theme="midnight-ink"` | 当前主题包 id；内置主题时移除 |

主题包的自定义 CSS 可以用 `html[data-theme="你的-id"]` 限定作用范围，避免影响其他主题。开发模式热重载的预览也会写入 `data-theme`，但不会改动已安装列表，停止预览后会恢复原来的主题选择。

---

## 4. 令牌体系

令牌分为四层：

```
语义令牌（可被主题包的 variants 覆盖）
  └─ 组件令牌（由语义令牌派生）
       └─ 媒体令牌（封面之上固定可读）
强调色令牌（内置主题下由用户选择；主题包可声明自己的变体）
```

### 4.1 语义令牌

主题包的 `variants.light` / `variants.dark` 只允许出现下表中的令牌。未知令牌会导致安装失败。

| 令牌 | 浅色默认值 | 暗色默认值 | 用途 |
| --- | --- | --- | --- |
| `--bg` | `#e6e6e2` | `#0b0c0f` | 页面背景 |
| `--surface` | `#f3f3ef` | `#131519` | 卡片、面板表面 |
| `--elevated` | `#ffffff` | `#1b1e23` | 浮层、菜单、弹窗 |
| `--fg` | `#101216` | `#f3f4f6` | 主文字 |
| `--muted` | `#545a63` | `#9aa1ab` | 次级文字 |
| `--dim` | `#8a8f97` | `#616873` | 弱化文字、占位符 |
| `--line` | `rgba(0,0,0,0.14)` | `rgba(255,255,255,0.14)` | 常规描边 |
| `--line-strong` | `rgba(0,0,0,0.34)` | `rgba(255,255,255,0.32)` | 强描边、滚动条 |
| `--hover` | `rgba(16,18,22,0.06)` | `rgba(255,255,255,0.07)` | 悬停底色 |
| `--active` | `rgba(16,18,22,0.11)` | `rgba(255,255,255,0.12)` | 按下 / 选中底色 |
| `--scrim` | `rgba(0,0,0,0.32)` | `rgba(0,0,0,0.55)` | 模态遮罩 |
| `--shadow` | `rgba(0,0,0,0.18)` | `rgba(0,0,0,0.5)` | 阴影颜色 |
| `--success` | `#16c79a` | 同浅色 | 成功状态 |
| `--success-fg` | `#101216` | 同浅色 | 成功状态上的文字 |
| `--warning` | `#f0a500` | 同浅色 | 警告状态 |
| `--warning-fg` | `#101216` | 同浅色 | 警告状态上的文字 |
| `--danger` | `#e63946` | 同浅色 | 错误 / 危险操作 |
| `--danger-fg` | `#ffffff` | 同浅色 | 危险色上的文字 |
| `--info` | `#3d7dff` | 同浅色 | 信息提示 |
| `--info-fg` | `#ffffff` | 同浅色 | 信息色上的文字 |

> 状态色在暗色模式下沿用浅色定义，是因为这些颜色本身在深色背景上仍然可读；主题包可以按需覆盖。

### 4.2 强调色令牌

| 令牌 | 说明 | 主题包能否覆盖 |
| --- | --- | --- |
| `--accent` | 当前强调色 | 仅能通过 `accents[].variants` 覆盖 |
| `--accent-fg` | 强调色上的文字颜色 | 仅能通过 `accents[].variants` 覆盖 |
| `--accent-soft` | 强调色的半透明版本 | 自动由 `--accent` 派生，无需覆盖 |

内置主题下，六个强调色由用户在界面中选择。启用声明了 `accents` 的主题包后，主题色选项会切换为该包声明的变体；切回内置主题时，会恢复用户原先选择的内置强调色。

内置强调色：

| id | 色值 | 前景色 |
| --- | --- | --- |
| `amber` | `#f0a500` | `#101216` |
| `orange` | `#ff6a00` | `#ffffff` |
| `cyan` | `#00b8d4` | `#101216` |
| `red` | `#e63946` | `#ffffff` |
| `green` | `#16c79a` | `#101216` |
| `blue` | `#3d7dff` | `#ffffff` |

强调色由 `src/lib/theme.ts` 中的 `accents` 定义，并由 `src/style.css` 的 `html[data-accent="..."]` 规则提供实际值。

### 4.3 组件令牌（主题包不可覆盖）

组件令牌由语义令牌派生，主题包覆盖语义令牌后会自动跟随：

| 令牌 | 默认值 | 用途 |
| --- | --- | --- |
| `--menu-bg` | `var(--elevated)` | 下拉菜单背景 |
| `--menu-bg-alt` | `var(--surface)` | 子菜单 / 次级菜单背景 |
| `--menu-fg` | `var(--fg)` | 菜单文字 |
| `--menu-line` | `var(--line)` | 菜单分隔线 |
| `--menu-hover` | `color-mix(in srgb, var(--fg) 14%, transparent)` | 菜单悬停底色 |
| `--menu-offset` | `color-mix(in srgb, var(--fg) 22%, transparent)` | 菜单偏移阴影层 |
| `--scrollbar-track` | `transparent` | 滚动条轨道 |
| `--scrollbar-thumb` | `var(--line-strong)` | 滚动条滑块 |
| `--scrollbar-thumb-hover` | `var(--accent)` | 滚动条悬停 |

### 4.4 媒体令牌（沉浸播放器专用）

沉浸播放页（AMLL 播放器）覆盖在专辑封面之上，因此使用固定为白色系的媒体令牌，保证任何主题下都可读：

| 令牌 | 默认值 | 用途 |
| --- | --- | --- |
| `--media-fg` | `#ffffff` | 封面上的主文字 |
| `--media-muted` | `rgba(255,255,255,0.72)` | 封面上的次级文字 |
| `--media-dim` | `rgba(255,255,255,0.55)` | 封面上的弱化文字 |
| `--media-line` | `rgba(255,255,255,0.22)` | 封面上的描边 |
| `--media-line-strong` | `rgba(255,255,255,0.5)` | 封面上的强描边 |
| `--media-accent` | `#ffffff` | 封面上的强调色 |
| `--media-accent-fg` | `#0b0c0f` | 媒体强调色上的文字 |
| `--media-accent-soft` | `rgba(255,255,255,0.18)` | 媒体强调色的半透明版本 |
| `--media-control-bg` | `#ffffff` | 媒体滑块手柄 |
| `--media-control-border` | `rgba(0,0,0,0.35)` | 媒体滑块手柄描边 |
| `--media-scrim` | `rgba(0,0,0,0.3)` | 媒体遮罩 |
| `--media-shadow` | `#000000` | 媒体渐变与阴影 |

### 4.5 非颜色令牌

| 令牌 | 值 | 说明 |
| --- | --- | --- |
| `--mask-ink` | `#000000` | `mask-image` 渐变使用的纯色模板，不是可见颜色 |

### 4.6 Tailwind 映射

`src/style.css` 的 `@theme inline` 把令牌暴露为 Tailwind 工具类，例如：

```html
<div class="bg-bg text-fg border border-line">
  <p class="text-muted">次级文字</p>
  <button class="bg-accent text-accent-fg">主要按钮</button>
  <span class="text-danger">错误</span>
  <span class="text-media/70">封面上的文字</span>
</div>
```

常用对应关系：

| 工具类 | 令牌 |
| --- | --- |
| `bg-bg` / `bg-surface` / `bg-elevated` | 对应语义背景 |
| `text-fg` / `text-muted` / `text-dim` | 对应文字 |
| `border-line` / `border-line-strong` | 对应描边 |
| `bg-accent` / `text-accent` / `text-accent-fg` | 强调色 |
| `text-success` / `text-warning` / `text-danger` / `text-info` | 状态色 |
| `bg-scrim` | 模态遮罩 |
| `text-media` / `bg-media-shadow` | 媒体前景色 / 媒体阴影（`@theme` 只映射了 `--media-fg` 与 `--media-shadow`，其余媒体令牌用 `var()`） |

### 4.7 使用规范

**推荐：**

```html
<!-- 使用语义令牌 -->
<div class="bg-surface text-fg border-line" />

<!-- 需要强调时使用强调色 -->
<button class="bg-accent text-accent-fg" />
```

**避免：**

```html
<!-- 不要写死颜色 -->
<div class="bg-[#1b1e23] text-white" />
<div style="color: #e63946" />
```

如果确实需要新的颜色语义，应先在 `src/style.css` 中增加令牌，再在组件中使用。

---

## 5. 主题包规范

### 5.1 文件形态

主题包支持两种格式：

1. **单个 JSON 清单**：`my-theme.json`
2. **ZIP 压缩包**：`my-theme.zip`

ZIP 结构示例：

```
my-theme.zip
├─ theme.json      # 必需
├─ theme.css       # 可选
└─ lyrics.html     # 可选：替换全屏歌词页
```

`theme.json` 可以位于压缩包根目录，也可以位于任意子目录（按文件名匹配，大小写不敏感）：

```
my-theme.zip
└─ my-theme/
   ├─ theme.json
   ├─ theme.css
   └─ lyrics.html
```

如果同时存在 `theme.json` 内的 `css` 字段与同目录的 `theme.css`，两者会按顺序拼接后一起注入。同目录的 `lyrics.html` 会覆盖清单里的内联 `lyricsHtml` 字段。

### 5.2 清单字段

| 字段 | 类型 | 必需 | 说明 |
| --- | --- | --- | --- |
| `schemaVersion` | `1` \| `2` | 否 | 省略时按 `1` 处理；`1` 会被规范化为 `2`，其他值会被拒绝 |
| `id` | `string` | 是 | 稳定标识；小写，匹配 `^[a-z0-9][a-z0-9._-]*$`，最长 64；`default` 为保留值 |
| `name` | `string` | 是 | 显示名称，最长 80 |
| `author` | `string` | 否 | 作者，最长 80；安装前会展示 |
| `version` | `string` | 否 | 版本号，最长 80 |
| `description` | `string` | 否 | 描述，最长 512 |
| `homepage` | `string` | 否 | 主页链接，最长 2048；安装前可点击打开 |
| `category` | `string` | 否 | 描述性主题类别，最长 40；显示在主题卡片与安装确认框中，不影响行为 |
| `variants` | `object` | 是 | 至少包含 `light` 或 `dark` 之一 |
| `variants.light` | `object` | 否 | 浅色令牌集合，不能为空对象 |
| `variants.dark` | `object` | 否 | 暗色令牌集合，不能为空对象 |
| `accents` | `array` | 否 | 主题包声明的主题色变体，最多 16 个 |
| `defaultAccent` | `string` | 否 | 默认主题色变体 id，必须存在于 `accents` 中；省略时使用第一个 |
| `css` | `string` | 否 | 自定义 CSS；不限制大小 |
| `lyricsHtml` | `string` | 否 | 内联单文件 HTML 歌词页；不限制大小，通常改用同目录的 `lyrics.html` |

### 5.3 主题色变体（`accents`）

主题包可以在 `accents` 中声明自己的主题色。启用该主题包后，**设置 → 外观** 与主题管理页的主题色选项会从内置六色切换为该包声明的变体。声明这些字段时建议将 `schemaVersion` 设为 `2`；省略或设为 `1` 仍会被接受并规范化。

```json
{
  "defaultAccent": "apple-red",
  "accents": [
    {
      "id": "apple-red",
      "name": "Apple Red",
      "swatch": "#fa2d48",
      "foreground": "#ffffff",
      "variants": {
        "dark": {
          "accent": "#ff453a",
          "accent-fg": "#ffffff"
        }
      }
    }
  ]
}
```

字段说明：

| 字段 | 类型 | 必需 | 说明 |
| --- | --- | --- | --- |
| `id` | `string` | 是 | 在主题包内唯一；格式与主题 `id` 相同，最长 64 |
| `name` | `string` | 是 | 显示名称，最长 80 |
| `swatch` | `string` | 是 | 色板预览色，也是未提供变体覆盖时的 `--accent` 值 |
| `foreground` | `string` | 是 | 色板上的文字颜色，也是未提供变体覆盖时的 `--accent-fg` 值 |
| `variants.light` | `object` | 否 | 浅色模式覆盖，不能为空对象 |
| `variants.dark` | `object` | 否 | 暗色模式覆盖，不能为空对象 |

行为规则：

- `variants.<mode>` 可以覆盖任意语义令牌，以及 `accent` / `accent-fg`。这让同一个主题色可以针对暗色背景微调明度。
- 未在变体中提供的令牌会沿用主题包的基础 `variants`。
- 主题色选择会按主题包分别保存（`welkin-theme-pack-accents`），重新启用该包时恢复上次选择。
- 主题包没有声明 `accents` 时，继续显示内置六色，行为与旧版本一致。
- 删除主题包会同时清除它保存的主题色选择。

### 5.4 `variants` 与模式回退

- 只提供 `dark` 的主题包：启用时会自动切换到暗色模式。
- 只提供 `light` 的主题包：启用时会自动切换到浅色模式。
- 两者都提供：保持用户当前模式。
- 设置页、主题管理页与首次设置向导会禁用主题包不支持的模式按钮。
- 如果当前模式不被支持（例如启动恢复或开发热重载时清单发生变化），会回退使用另一个可用变体的令牌，界面不会崩溃。

### 5.5 令牌值

- 每个值必须是非空字符串。
- 值会通过 CSSOM 的 `setProperty` 写入，不会做字符串拼接，因此不存在 CSS 注入问题。
- 建议使用合法 CSS 颜色或 `color-mix()`；无效值会被浏览器忽略。

### 5.6 校验与限制

| 项目 | 限制 |
| --- | --- |
| 清单 JSON | 必须是对象 |
| `schemaVersion` | 支持 `1`（规范化为 `2`）与 `2` |
| `id` | 必填，格式见上；不能是 `default` |
| `name` | 必填，非空，最长 80 |
| `category` | 可选，非空字符串，最长 40 |
| 令牌名 | 必须在白名单内 |
| 令牌值 | 必须是非空字符串 |
| 变体 | `light` / `dark` 至少一个，且每个变体不能为空 |
| 主题色数量 | 最多 16 个，id 不能重复 |
| 主题色 id | 与主题 `id` 规则相同 |
| 主题色名称 | 必填，最长 80 |
| `swatch` / `foreground` | 必填，非空，最长 64 |
| 主题色变体 | 可覆盖语义令牌与 `accent` / `accent-fg`；每个变体不能为空 |
| `defaultAccent` | 必须匹配已声明的主题色 id |
| CSS | 不限制大小；清单内 `css` 与同目录 `theme.css` 会按顺序拼接后注入 |
| 歌词页 | 不限制大小；允许把图片、字体等资源内联进单个 HTML |
| 单个文件大小 | 不限制；超大文件会占用更多内存、加载更慢，并可能超出 `localStorage` 配额 |
| ZIP 压缩方式 | 仅 store（0）与 deflate（8）；不支持 zip64 |

### 5.7 完整示例

`theme.json`：

```json
{
  "schemaVersion": 2,
  "id": "midnight-ink",
  "name": "Midnight Ink",
  "author": "Example Author",
  "version": "1.0.0",
  "category": "minimal",
  "description": "A cold, low-contrast dark theme with a warm paper-white light variant.",
  "homepage": "https://example.com/midnight-ink",
  "variants": {
    "light": {
      "bg": "#f4f3ef",
      "surface": "#fbfaf7",
      "elevated": "#ffffff",
      "fg": "#17181c",
      "muted": "#5a5d66",
      "dim": "#8c9099",
      "line": "rgba(0, 0, 0, 0.13)",
      "line-strong": "rgba(0, 0, 0, 0.32)",
      "hover": "rgba(23, 24, 28, 0.05)",
      "active": "rgba(23, 24, 28, 0.1)",
      "scrim": "rgba(0, 0, 0, 0.3)",
      "shadow": "rgba(0, 0, 0, 0.16)"
    },
    "dark": {
      "bg": "#05070a",
      "surface": "#0c1016",
      "elevated": "#121821",
      "fg": "#e8edf5",
      "muted": "#8b95a7",
      "dim": "#586273",
      "line": "rgba(255, 255, 255, 0.12)",
      "line-strong": "rgba(255, 255, 255, 0.3)",
      "hover": "rgba(232, 237, 245, 0.06)",
      "active": "rgba(232, 237, 245, 0.12)",
      "scrim": "rgba(0, 0, 0, 0.6)",
      "shadow": "rgba(0, 0, 0, 0.5)",
      "success": "#2fd4a7",
      "warning": "#f5b942",
      "danger": "#ff5c6c",
      "info": "#6aa1ff"
    }
  },
  "defaultAccent": "ink-blue",
  "accents": [
    {
      "id": "ink-blue",
      "name": "Ink Blue",
      "swatch": "#6aa1ff",
      "foreground": "#0b1220",
      "variants": {
        "light": {
          "accent": "#3d7dff",
          "accent-fg": "#ffffff"
        }
      }
    },
    {
      "id": "paper-warm",
      "name": "Paper Warm",
      "swatch": "#c9a227",
      "foreground": "#101216"
    }
  ],
  "css": "html[data-theme=\"midnight-ink\"] .ak-frame { border-radius: 2px; }"
}
```

`theme.css`（可选，与 `theme.json` 中的 `css` 会拼接）：

```css
html[data-theme="midnight-ink"] .ak-frame {
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.28);
}

html[data-theme="midnight-ink"] .amll-page {
  --media-accent: #d9e6ff;
}
```

### 5.8 制作步骤

1. 新建目录，例如 `midnight-ink/`。
2. 创建 `theme.json`，填写 `id`、`name`、`category` 与 `variants`。
3. 如果需要自己的主题色，在 `accents` 中声明变体，并用 `defaultAccent` 指定默认项。
4. 如果需要额外样式，创建 `theme.css`，并尽量用 `html[data-theme="你的-id"]` 限定作用范围。
5. 如果需要替换全屏歌词页，创建 `lyrics.html`（见 5.10）。
6. 在开发模式下使用热重载边改边看（见 5.9），无需反复打包和安装。
7. 确认无误后，将文件打包为 `midnight-ink.zip`，或直接使用 `theme.json`。
8. 打开 **设置 → 外观 → 管理主题 → 安装主题包**，选择文件并确认安全提示。
9. 在浅色和暗色模式下分别检查每个主题色变体、文字对比度、按钮、菜单、播放页与设置页。

> 如果给专辑封面加圆角，不要只给 `img` 写 `border-radius`。封面父容器通常带有纯色占位背景，只圆图片会让四角露出底色。应同时圆角父容器，并让图片继承它，例如：
>
> ```css
> html[data-theme="midnight-ink"] :is(span, div, button, a):has(> img.object-cover):not([class*="rounded"]) {
>   border-radius: 8px;
>   overflow: hidden;
> }
>
> html[data-theme="midnight-ink"] img.object-cover {
>   border-radius: inherit;
> }
> ```

可参考完整示例：[`example/themes/apple-music/`](../example/themes/apple-music/)。打包脚本见 [`example/themes/package.py`](../example/themes/package.py)。

### 5.9 开发模式热重载

开发构建（`pnpm dev` 或 `pnpm tauri dev`）会在 **设置 → 常规** 中出现 **开发者** 卡片。打开 **开发者模式** 后，**主题管理页** 才会显示 **开发热重载** 面板。它直接读取你选择的未打包主题目录，保存 `theme.json`、`theme.css` 或 `lyrics.html` 后自动重新校验并应用，不需要重新打包或安装。

工作方式：

1. 打开 **设置 → 常规 → 开发者 → 开发者模式**。该开关只存在于开发构建，保存在本机，不会同步，也不会出现在正式版中。
2. 进入 **设置 → 外观 → 管理主题**，在 **开发热重载** 面板中选择目录。点击 **选择目录** 会打开系统目录选择器；也可以直接输入绝对路径，或相对项目根目录的路径（默认是 `example/themes`）。
3. 点击 **加载目录** 扫描。目录本身或其一级子目录中包含 `theme.json` 时就会被列出。
4. 选择主题并点击 **开始热重载**。应用会轮询选中的文件（约 700 ms），发生修改后立即重新应用。
5. 预览期间可以正常切换浅色 / 暗色与主题色；预览包不会写入已安装列表，停止后恢复进入预览前的主题。
6. 如果保存到一半导致 JSON / 清单校验失败，面板会显示错误并保留上一次有效的预览；修正文件后自动恢复。

不需要把主题放进仓库的 `example/themes`：你可以选择任意本地目录。之前的 `WELKIN_THEME_DEV_DIRS` 环境变量已移除，目录完全由界面选择并记录。

实现上，`vite.config.ts` 的 `themeDevPlugin` 只存在于开发服务器，提供只读的目录扫描与文件读取端点；生产构建不会启用，也不会读取本地主题目录。热重载状态保存在 `welkin-theme-dev`（记录当前目录与选中的主题 key），页面重载或重启开发服务器后会自动恢复上一次的监听。

> 热重载只适用于开发模式。发布给用户的主题仍然必须打包为 `.json` / `.zip` 并通过安装流程写入。

> 安全提示：开发中间件会按界面传入的路径读取本机任意目录中的 `theme.json` / `theme.css` / `lyrics.html`。它只监听 `localhost`、只存在于开发服务器，并且需要一个同时包含 `theme.json` 的目录才会返回内容。不要把开发服务器暴露到公网。

### 5.10 单文件歌词页（`lyrics.html`）

主题包可以携带一个 `lyrics.html`，在主题启用时替换**经典全屏播放页**（`src/views/PlayerView.vue` 那一套布局），而不是 AMLL 渲染器。也就是说：

- 默认（未开启「使用 AMLL 歌词」）且当前主题包提供 `lyrics.html` 时，点击播放页会显示这个 HTML。
- 开启 AMLL 后仍使用 AMLL 播放页，主题包的 `lyrics.html` 不会介入。
- 页面占满整个全屏播放区域，`PlayerView` 的封面、进度条、按钮和歌词列表都不再渲染。
- 页面按 `Esc` 会退出播放页；也可以调用桥接命令关闭。

示例见 [`example/themes/vector/lyrics.html`](../example/themes/vector/lyrics.html)。它的布局刻意沿用经典播放页：左侧封面与播放控制，右侧歌词；你可以整体重写。

#### 5.10.1 运行环境

`lyrics.html` 运行在一个 **sandbox iframe** 中：

- `sandbox="allow-scripts"`，没有 `allow-same-origin`。页面拿不到父应用的 DOM、`localStorage` 或 Tauri IPC 对象。
- 页面通过 `window.parent.postMessage` 与父应用通信，父应用只接受来自这个 iframe 的消息。
- 父应用会把主题令牌写成 iframe 根元素的 CSS 变量，并把 `data-mode`、`data-accent`、`data-theme` 设到根元素上。
- 封面会先由父应用从缓存读取（或抓取 URL）并转换成 `data:` URL，再随 `track` 推送，避免沙箱 iframe 无法加载 `asset:` 或相对路径。
- 桥接会额外注入 `[hidden]{display:none!important}`，保证依赖 `hidden` 属性切换封面占位符之类的写法正常工作。
- 页面中的脚本可以运行。为支持单文件模式，应用 CSP 的 `script-src` 增加了 `'unsafe-inline'`，iframe 也会继承这条策略；这是本功能对主界面 CSP 的已知取舍。iframe 本身没有同源权限，因此仍不能读取应用 DOM 或存储。
- `connect-src` 仍然受限，页面不能任意请求公网 API。图片建议使用 `data:` URL；ZIP 中 `lyrics.html` 之外的资源不会被打包或解压。
- 页面加载失败或脚本报错时 iframe 会空白；按 `Esc` 或切换主题即可退出。

#### 5.10.2 `window.welkin`

父应用会在页面自己的脚本执行前注入一个只读的全局对象：

```ts
interface WelkinLyricsBridge {
  version: 1;
  readonly state: WelkinLyricsState;
  readonly track: TrackPayload | null;
  readonly lyrics: LyricsPayload | null;
  readonly progress: ProgressPayload | null;
  readonly theme: ThemePayload | null;
  readonly settings: SettingsPayload | null;

  /** 订阅状态；回调会立即收到当前状态，返回取消订阅函数。 */
  onState(callback: (state: WelkinLyricsState, message: BridgeMessage) => void): () => void;

  /** 向应用发送播放指令。 */
  command(name: CommandName, value?: unknown): void;

  /** 等价于 command("close")。 */
  close(): void;
}
```

状态对象字段：

```ts
interface TrackPayload {
  id: number;
  title: string;
  artist: string;
  album: string;
  cover: string;       // 封面 data: URL（由父应用读取缓存并转换）；没有时为空字符串
  color: string;       // 主色，可用于背景渐变
  path: string;
  sourceId: string;
  durationText: string;
}

interface LyricsPayload {
  status: "idle" | "loading" | "ready" | "error";
  hasLyrics: boolean;
  suppressed: boolean; // 用户禁用了这首歌的歌词
  lines: Array<{
    id?: string;
    startTime: number; // 毫秒
    endTime: number;   // 毫秒
    words: Array<{
      word: string;
      startTime: number;
      endTime: number;
      ruby?: Array<{ word: string; startTime: number; endTime: number }>;
    }>;
    translatedLyric: string;
    romanLyric: string;
    isBG: boolean;    // 背景和声
    isDuet: boolean;  // 对唱第二声部
  }>;
}

interface ProgressPayload {
  isPlaying: boolean;
  position: number;      // 秒
  duration: number;      // 秒
  progress: number;      // 0–100
  bufferedProgress: number;
  volume: number;        // 0–100
  muted: boolean;
  repeat: "off" | "all" | "one";
  shuffle: boolean;
  orderLocked: boolean;
  activeIndex: number;   // 主歌词行索引，没有时为 -1
  activeIndices: number[]; // 所有当前活跃行（含背景 / 对唱）
  outputRate: number;
}

interface ThemePayload {
  id: string;      // 主题包 id；内置主题为空字符串
  mode: "light" | "dark";
  accent: string;
  tokens: Record<string, string>; // --bg / --surface / --accent ...
}

interface SettingsPayload {
  lineSize: number;
  translationSize: number;
  lineSpacing: number;
  translate: boolean;
  ruby: boolean;
  fontWeight: number;
  fontFamilies: string[];
}
```

`message.type` 为 `track` / `lyrics` / `progress` / `theme` / `settings` / `state` / `init`。`progress` 约每 100 ms 推送一次；`lyrics` 只在歌词数据变化时推送，避免重复传输整份歌词。

支持的播放指令：

| `command` | `value` | 作用 |
| --- | --- | --- |
| `toggle` | — | 播放 / 暂停 |
| `play` / `pause` | — | 明确播放或暂停 |
| `next` / `previous` | — | 上一首 / 下一首 |
| `seek` | 秒 | 跳到绝对时间 |
| `seek-progress` | 0–100 | 按百分比跳转 |
| `volume` | 0–100 | 设置音量 |
| `mute` | — | 切换静音 |
| `shuffle` | 可选布尔值 | 切换或设置随机播放 |
| `repeat` | — | 循环关闭 → 全部 → 单曲 |
| `close` | — | 退出全屏播放页 |

#### 5.10.3 主题令牌与样式

注入时，页面根元素已经有当前主题的 CSS 变量，例如：

```css
body {
  background: var(--bg);
  color: var(--fg);
  accent-color: var(--accent);
}
```

可直接使用的变量包括 `--bg`、`--surface`、`--elevated`、`--fg`、`--muted`、`--dim`、`--line`、`--line-strong`、`--hover`、`--active`、`--scrim`、`--shadow`、`--success`、`--warning`、`--danger`、`--info`、`--accent`、`--accent-fg`。变量会随浅色 / 暗色和主题色切换实时更新。

#### 5.10.4 开发与打包

- 开发热重载会同时监视 `lyrics.html`；保存后 iframe 会重新加载并自动恢复状态。
- ZIP 包会读取与 `theme.json` 同目录（或子目录）的 `lyrics.html`；单文件 JSON 清单则使用内联的 `lyricsHtml` 字段。
- 已安装主题包会把 HTML 一起写入 `localStorage`，所以文件越大越占配额。
- 发布前请在窄屏、浅色 / 暗色、有歌词 / 无歌词、逐字 / 仅行级时间戳下分别检查。

> 安全提示：`lyrics.html` 可以执行脚本。虽然它在无同源的沙箱中运行、不能读取应用页面或本地存储，但可以向应用发送播放指令并加载允许范围内的网络资源。安装前会单独提示这一点，只应安装可信来源的歌词页。

---

## 6. CSS 受控逃生口

### 6.1 为什么允许 CSS

令牌系统覆盖了绝大多数界面，但第三方主题可能希望实现：

- 更复杂的背景纹理
- 自定义圆角、阴影、边框
- 针对特定页面或组件的微调

因此主题包可以携带 CSS。这是有意的 **逃生口**，不是默认推荐做法。

### 6.2 注入方式

- 主题激活时，CSS 会被写入 `<head>` 中一个独立的 `<style id="welkin-theme-css">` 元素。
- 该元素位于打包样式之后，因此可以覆盖内置样式。
- 切换主题或回到内置主题时，该元素会被移除或替换。
- 同一时间只会存在一个主题包的 CSS。
- Tauri 默认会在编译时向 CSP 注入 nonce / hash；CSP 中一旦出现 nonce 或 hash，`'unsafe-inline'` 就会失效，运行时插入的 `<style>` 和沙箱歌词页里的内联 `<script>` 都会被拦截。为保证主题 CSS 与 `lyrics.html` 在正式构建中可用，`src-tauri/tauri.conf.json` 通过 `dangerousDisableAssetCspModification` 关闭了 `style-src` 与 `script-src` 的这项自动注入；显式 CSP 仍然只允许同源资源和内联内容。

### 6.3 安全边界

- CSS 不是 JavaScript，无法直接执行脚本。
- 但 CSS 可以通过 `url()`、`@import` 等加载外部资源，可能泄露网络信息（IP、请求头等），也可能遮挡或伪造界面控件。
- Welkin 无法审核第三方主题包的内容，因此在安装前会明确展示作者信息和安全警告，并要求用户确认。
- 主题包只保存在本机 `localStorage`，不会上传或跨设备同步。

### 6.4 最佳实践

- 使用 `html[data-theme="your-id"]` 限定选择器，避免影响其他主题。
- 避免 `@import` 远程样式表。
- 避免隐藏或移动关键控件（如关闭按钮、确认按钮）。
- 避免依赖外部字体或图片；主题包本身不会携带这些资源。
- 尽量优先通过 `variants` 覆盖语义令牌，CSS 只做令牌无法表达的部分。

---

## 7. 安装与生命周期

### 7.1 安装流程

```
选择文件
  → 读取 .json / .zip
  → 解析清单
  → 校验 schema、id、name、令牌、主题色变体、CSS 与歌词页内容
  → 展示作者信息与安全警告
  → 用户确认
  → 写入已安装列表
  → 立即激活（可关闭）
```

### 7.2 安装 / 覆盖

- 相同 `id` 的主题包会被视为同一主题。
- 再次安装同 `id` 主题包会覆盖旧版本，确认框会额外提示“将覆盖已存在的主题包”。
- 已安装列表按 `id` 去重。

### 7.3 激活

- 激活主题包时，如果当前模式不被支持，会自动切换到可用模式。
- 主题包提供 `lyricsHtml` 时，未开启 AMLL 的全屏播放页会改为该单文件 HTML（见 5.10）。
- 主题包声明了 `accents` 时，主题色选择器切换为该包的变体；未声明时继续使用内置六色。
- 激活内置主题不会删除已安装的主题包，只是不再应用它们。
- 切换主题色不会取消当前主题包；主题包声明的选择按主题分别保存。
- 开发模式热重载的预览优先级高于已安装主题，但它只存在于当前开发会话，不会进入已安装列表。

### 7.4 删除

- 删除非当前主题：只从列表移除。
- 删除当前主题：立即回到内置主题。
- 删除操作需要二次确认。

### 7.5 启动恢复

应用启动时：

1. `index.html` 的预启动脚本先读取 `welkin-theme` / `welkin-accent`，并尝试应用当前主题包的令牌与已保存的主题色变体，尽量让首屏直接使用正确配色。
2. Pinia 主题 store 读取 `welkin-theme-pack` 与 `welkin-theme-packs`，重新校验已安装清单。
3. 如果当前主题包仍然存在，则应用其令牌、主题色变体与 CSS；否则回退到内置主题并修正存储值。
4. 开发构建若开启了开发者模式且存在 `welkin-theme-dev`，会恢复热重载监听，并以磁盘上的最新内容覆盖预览；该预览不写入已安装列表。

> 预启动脚本只做最小化解析；清单损坏或校验失败时，store 会修正状态。若主题包携带自定义 CSS，首屏可能短暂缺少这些样式，随后补齐。

---

## 8. 存储与持久化

| 键 | 内容 | 说明 |
| --- | --- | --- |
| `welkin-theme` | `"light"` / `"dark"` | 旧键，保持兼容 |
| `welkin-accent` | 强调色 id | 旧键，保持兼容 |
| `welkin-theme-pack` | 当前主题包 id 或 `"default"` | 新增 |
| `welkin-theme-packs` | 已安装主题包清单数组的 JSON | 新增 |
| `welkin-theme-pack-accents` | 每个主题包上次选择的主题色 id，JSON 对象 | 新增 |
| `welkin-theme-dev` | 开发模式热重载的目录与选中的主题 key，JSON 对象 | 仅开发模式写入，生产构建不读取 |
| `welkin-developer-mode` | 开发者模式开关（`"0"` / `"1"`） | 仅开发构建写入，正式版固定为关闭 |

说明：

- 所有外观设置都是 **设备本地** 的，不写入同步 profile。
- 主题包包含 CSS 或 `lyricsHtml` 时会占用较多空间；`localStorage` 写入失败会被静默忽略，当前会话仍然可用，但重启后可能丢失。若安装大量大体积主题包，建议删除不用的主题。
- 损坏的已安装清单条目会在启动时被跳过，不会导致整个主题列表不可用。

---

## 9. 源码与 API

### 9.1 数据流

```
用户操作
  → ThemesView / SettingsView / SetupWizard
  → useThemeStore()
  → applyThemeAppearance()
  → <html> 上的 class / data 属性 / 内联令牌 / <style id="welkin-theme-css">
```

### 9.2 `src/lib/theme.ts`

主要导出：

```ts
type ThemeMode = "light" | "dark";
type Theme = ThemeMode; // 兼容旧命名
type Accent = "amber" | "orange" | "cyan" | "red" | "green" | "blue";

const accents: readonly AccentDefinition[];
const THEME_TOKEN_NAMES: readonly ThemeToken[];
const THEME_ACCENT_TOKEN_NAMES: readonly ThemeAccentToken[];
const DEFAULT_THEME_ID = "default";

const THEME_MODE_STORAGE_KEY = "welkin-theme";
const ACCENT_STORAGE_KEY = "welkin-accent";
const THEME_PACK_STORAGE_KEY = "welkin-theme-pack";
const THEME_PACKS_STORAGE_KEY = "welkin-theme-packs";
const THEME_PACK_ACCENTS_STORAGE_KEY = "welkin-theme-pack-accents";

function isAccent(value: unknown): value is Accent;
function readStoredThemeMode(): ThemeMode;
function readStoredAccent(): Accent;
function readStoredThemeId(): string;

function parseThemeManifest(raw: unknown): ThemeManifest;
function parseThemeManifestJson(text: string): ThemeManifest;
function themeSupportsMode(theme: ThemeManifest, mode: ThemeMode): boolean;
function themeTokensForMode(theme: ThemeManifest, mode: ThemeMode): ThemeTokens | undefined;
function themeDefaultAccent(theme: ThemeManifest): ThemeAccentDefinition | undefined;
function themeAccentById(theme: ThemeManifest, id: string | undefined): ThemeAccentDefinition | undefined;

function applyThemeAppearance(appearance: ThemeAppearance, root?: HTMLElement): void;
```

`ThemeManifest` 结构：

```ts
interface ThemeManifest {
  schemaVersion: 2; // v1 清单读入后也会规范化为 2
  id: string;
  name: string;
  author?: string;
  version?: string;
  description?: string;
  homepage?: string;
  category?: string;
  variants: {
    light?: Partial<Record<ThemeToken, string>>;
    dark?: Partial<Record<ThemeToken, string>>;
  };
  accents?: ThemeAccentDefinition[];
  defaultAccent?: string;
  css?: string;
  lyricsHtml?: string; // 可选单文件歌词页
}

interface ThemeAccentDefinition {
  id: string;
  name: string;
  swatch: string;
  foreground: string;
  variants?: {
    light?: Partial<Record<ThemeToken | "accent" | "accent-fg", string>>;
    dark?: Partial<Record<ThemeToken | "accent" | "accent-fg", string>>;
  };
}
```

### 9.3 `src/lib/themePack.ts`

```ts
function readThemePackFile(file: File): Promise<ThemeManifest>;
```

- `.json`：直接读取并校验；可用内联 `lyricsHtml` 字段携带歌词页。
- `.zip`：读取中央目录，解压 `theme.json`、可选的 `theme.css` 与可选的 `lyrics.html`，支持 store 与 deflate。
- 依赖平台提供 `DecompressionStream("deflate-raw")`；不支持时会返回可读错误。

### 9.4 `src/stores/theme.ts`

```ts
const theme = useThemeStore();

theme.mode;            // "light" | "dark"
theme.accent;          // 内置强调色
theme.packs;           // ThemeManifest[]
theme.activeId;        // 当前主题包 id 或 "default"
theme.activePack;      // 当前安装的主题包或 null
theme.appliedPack;     // 实际生效的主题包（开发预览优先）
theme.isDefaultActive; // 是否使用内置主题
theme.devPack;         // 开发热重载预览的清单或 null
theme.devActive;       // 是否正在预览开发主题

theme.selectedPackAccent; // 当前主题包选中的变体或 null
theme.accentOptions;      // 当前应展示的主题色选项（内置或主题包声明）
theme.activeAccentId;     // 当前高亮的主题色 id

theme.setAccent(id);                    // 选择内置强调色或主题包变体
theme.accentForPack(id);                // 查询某主题包会使用的变体
theme.installPack(manifest, activate?); // 安装 / 覆盖
theme.uninstallPack(id);                // 删除
theme.activatePack(id);                 // 激活
theme.useDefaultTheme();                // 回到内置主题
theme.applyDevPack(manifest);           // 应用开发预览（不写入已安装列表）
theme.clearDevPack();                   // 结束开发预览并恢复已安装主题
theme.apply();                          // 手动重新应用
```

### 9.5 `src/lib/themeDev.ts`

```ts
const themeDevAvailable: boolean; // import.meta.env.DEV

interface ThemeDevPack {
  key: string;   // 中间件使用的包目录 key（相对所选根目录）
  id: string;    // 清单 id（清单无效时为空）
  name: string;  // 清单名称或目录名
  dir: string;   // 相对所选根目录的目录，用于界面展示
  mtime: number;
}

const themeDev: ThemeDevState; // { root, packs, key, status, error, updatedAt }

function refreshThemeDevPacks(dir: string): Promise<ThemeDevPack[]>;
function startThemeDev(root: string, key: string): Promise<void>;
function stopThemeDev(): void;
function resumeThemeDev(): Promise<void>;
```

- `refreshThemeDevPacks(dir)` 请求开发中间件扫描所选目录；相对路径按项目根目录解析。
- `startThemeDev(root, key)` 每 700 ms 读取一次选中包目录的 `theme.json` / `theme.css` / `lyrics.html`，变化时调用 `theme.applyDevPack()`。
- 清单校验失败时保留上一次有效预览，并在面板中显示错误。
- `stopThemeDev()` 清除 `welkin-theme-dev` 并恢复到进入预览前的主题。
- `resumeThemeDev()` 只在开发构建的启动阶段、且开发者模式开启时调用；它从 `welkin-theme-dev` 读取目录与 key 后恢复监听。

开发者模式本身在 `src/lib/developerMode.ts` 中：`developerMode` 是响应式开关，持久化到 `welkin-developer-mode`；`developerModeAvailable` 等于 `import.meta.env.DEV`，正式构建中开关为 `false`，界面也不会显示。

### 9.6 新增一个主题令牌

如果现有令牌无法表达新的语义：

1. 在 `src/style.css` 中为 `:root` 和 `.dark` 增加默认值。
2. 在 `@theme inline` 中增加 Tailwind 映射（如需要工具类）。
3. 在 `src/lib/theme.ts` 的 `THEME_TOKEN_NAMES` 中加入令牌名，使其可被主题包覆盖。
4. 在组件中使用 `var(--your-token)` 或对应工具类。
5. 更新本文档的令牌表。

> 注意：组件令牌与媒体令牌故意不加入 `THEME_TOKEN_NAMES`，以免主题包破坏组件一致性。

### 9.7 新增一个内置强调色

1. 在 `src/lib/theme.ts` 的 `Accent` 类型与 `accents` 数组中加入 id、色值、前景色、i18n key。
2. 在 `src/style.css` 中加入 `html[data-accent="your-id"] { ... }`。
3. 在 `src/i18n.ts` 的中英文 `accent` 块中加入名称。
4. 更新 `index.html` 首屏脚本中的强调色规则（如需要）。

> 如果只是某个主题包需要额外颜色，不需要修改应用源码；在清单的 `accents` 中声明即可。

### 9.8 单文件歌词页桥接

- `src/lib/lyricsHtml.ts`：`buildLyricsDocument(html, theme)` 在页面 `<head>` 中注入桥接脚本与初始主题；同时定义消息类型与 `LYRICS_MESSAGE_SOURCE`。
- `src/views/HtmlLyricsView.vue`：负责 iframe、`postMessage` 双向桥接、100 ms 进度同步与播放指令。
- `src/App.vue`：未开启 AMLL 且当前主题包含 `lyricsHtml` 时，用 `HtmlLyricsView` 代替 `PlayerView`。
- `src-tauri/tauri.conf.json`：CSP 允许内联脚本与 `srcdoc` iframe；iframe 本身没有同源权限。

如果需要扩展桥接字段，请同时更新 `LyricsBridge*` 类型、`lyricsHtml.ts` 的注入脚本、`HtmlLyricsView.vue` 的发送逻辑和本节文档。

---

## 10. 故障排查

### 安装时报“无法读取主题包”

- 确认文件扩展名是 `.json` 或 `.zip`。
- 确认 JSON 语法正确。
- 确认 `id`、`name`、`variants` 存在。
- 确认没有使用未知令牌名。
- 确认 `id` 不是保留值 `default`。

### ZIP 安装失败

- 确认压缩包内有 `theme.json`。
- 确认压缩方式为 store 或 deflate，而非 zip64 / bzip2 / lzma。
- 压缩包没有大小上限；如果文件特别大，请确认设备内存充足，并注意安装后会一并写入 `localStorage`。
- 某些旧版 WebView 可能不支持 `DecompressionStream("deflate-raw")`，此时请改用 `.json` 主题包。

### 主题已启用但颜色没变

- 确认主题包为该模式提供了 `variants.light` / `variants.dark`；否则会回退到另一个变体。
- 确认令牌名拼写正确；拼错的令牌会导致安装失败，而不是静默忽略。
- 检查是否有自定义 CSS 覆盖了目标元素。

### 主题已启用但主题色选项没变化

- 确认主题包声明了 `accents`；没有声明时继续显示内置六色。
- 确认主题色变体 id 唯一，且 `defaultAccent` 指向已声明的 id，否则安装会失败。
- 主题色选择按主题包保存；切回该包时会恢复上次选择。

### 自定义 CSS 影响了其他主题

- 使用 `html[data-theme="your-id"]` 限定选择器。
- 避免全局 `*`、`body`、`:root` 等无作用域选择器。

### 自定义歌词页没有显示

- 确认当前主题包包含 `lyrics.html` 或内联 `lyricsHtml`，且安装确认框显示了「包含自定义歌词页」。
- 该页面只替换经典全屏播放页；**设置 → 歌词 → 使用 AMLL 歌词** 开启时仍使用 AMLL。
- 打开全屏播放页后如果空白，检查页面脚本是否报错；按 `Esc` 或切换主题即可退出。
- 开发热重载下保存 `lyrics.html` 后会自动重新加载；若没有变化，确认文件就在选中包目录内。

### 自定义歌词页无法加载图片或请求接口

- 父应用 CSP 限制了任意公网请求；页面不能像普通浏览器页面一样访问外部 API。
- ZIP 中除 `theme.json` / `theme.css` / `lyrics.html` 外的文件不会被解压；图片请使用 `data:` URL。
- 封面 URL 由 `window.welkin.track.cover` 提供，可直接用于 `<img>`。

### 重启后主题丢失

- `localStorage` 可能因隐私模式、存储配额或手动清理而不可用。
- 主题包越大，越容易触及配额；可删除不用的主题包后重新安装。

### 开发热重载没有出现

- **开发热重载** 面板只在 `pnpm dev` / `pnpm tauri dev` 下显示，生产安装包不会出现。
- 需要先在 **设置 → 常规 → 开发者** 中打开 **开发者模式**。
- 目录可以任意选择，不必放在 `example/themes`；相对路径按项目根目录解析。
- 目录本身或它的一级子目录必须包含 `theme.json`。
- 浏览器里没有系统目录选择器时，请手动输入路径。
- 如果面板显示读取失败，先修正 JSON；上一次有效的预览会保留在屏幕上。

### 首屏样式与自定义 CSS

`index.html` 的预启动脚本会尽量提前应用当前主题包的令牌与主题色变体，减少首屏闪烁；但主题包携带的 **自定义 CSS** 会在 Vue 启动后注入，因此复杂样式仍可能晚一帧出现。如果首屏完全使用了内置配色，请检查 `localStorage` 中的主题包清单是否损坏或已被清理。

---

## 11. 安全声明

主题包是第三方内容。Welkin 会校验清单结构，但 **无法审核 CSS 与 `lyrics.html` 的实际行为**。请只安装来自可信来源的主题包，并在安装前阅读作者信息与警告。

主题包不能：

- 覆盖用户的内置强调色选择（只能提供自己的主题色变体）
- 写入跨设备同步的 profile
- 在未确认的情况下被安装
- 从自定义歌词页读取应用 DOM、`localStorage` 或 Tauri IPC（iframe 无同源权限）

主题包可以：

- 覆盖语义颜色令牌
- 声明自己的主题色变体与类别
- 注入自定义 CSS
- 通过 CSS 加载外部资源（这是主要风险来源）
- 在 `lyrics.html` 中执行脚本，并通过桥接发送播放指令、读取当前歌曲与歌词

---

## 12. 当前限制与后续计划

已实现：

- 令牌定义与浅色 / 暗色 / 强调色体系
- 主题管理页面与设置入口
- JSON / ZIP 主题包解析、校验与安装
- 主题包声明主题色变体、默认变体与类别
- 作者信息与安全警告
- 主题包 CSS 注入与清理
- 单文件 HTML 歌词页（沙箱 iframe + `postMessage` 桥接）
- 本地持久化与损坏数据容错
- 开发模式主题包热重载（开发者开关 + 任意本地目录，开发服务器只读扫描）

尚未实现：

- 主题包市场或在线安装
- ZIP64 / 其他压缩算法
- 主题包预览图 / 截图字段
- 主题包签名或来源验证

---

## 13. 相关文档

- [README](../README.md)
- [English README](../README.en.md)
- [示例主题包：Apple Music](../example/themes/apple-music/)
- [示例主题包：Pressroom](../example/themes/pressroom/)
- [示例主题包：Vector](../example/themes/vector/)
- [示例主题包：Clay](../example/themes/clay/)
- [示例主题包：Blackbox](../example/themes/blackbox/)
- [主题包打包脚本](../example/themes/package.py)
- [许可证](../LICENSE)
