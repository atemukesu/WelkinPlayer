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
| `src/stores/theme.ts` | 当前模式、强调色、已安装主题包与持久化 |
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
3. **强调色归用户所有**：浅色 / 暗色与强调色是每台设备的偏好，主题包不能覆盖用户的强调色选择。
4. **主题包按设备保存**：主题不会写入跨设备同步的 profile，避免一台设备的外观影响另一台。
5. **受控逃生口**：主题包可以携带自定义 CSS，但安装前必须展示作者信息与安全警告，并由用户明确确认。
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

- 主题名称
- 作者
- 版本
- 主页（如果有）
- 是否包含自定义 CSS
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
  mode: "light" | "dark";   // 界面亮度
  accent: Accent;           // 强调色，用户选择
  theme?: ThemeManifest | null; // 当前主题包，null 表示内置主题
}
```

### 3.1 生效顺序

1. `:root` 与 `.dark` 提供内置语义令牌。
2. 主题包的令牌以 **内联自定义属性** 写到 `<html>` 上，优先级高于内置样式。
3. 强调色由 `html[data-accent="..."]` 规则提供，主题包不能覆盖。
4. 组件令牌与媒体令牌从语义令牌派生，自动跟随主题包变化。

### 3.2 状态标记

应用外观时会设置：

| 标记 | 示例 | 含义 |
| --- | --- | --- |
| `html.dark` | 有 / 无 | 暗色模式 |
| `html[data-accent]` | `data-accent="cyan"` | 当前强调色 |
| `html[data-theme]` | `data-theme="midnight-ink"` | 当前主题包 id；内置主题时移除 |

主题包的自定义 CSS 可以用 `html[data-theme="你的-id"]` 限定作用范围，避免影响其他主题。

---

## 4. 令牌体系

令牌分为四层：

```
语义令牌（可被主题包覆盖）
  └─ 组件令牌（由语义令牌派生）
       └─ 媒体令牌（封面之上固定可读）
强调色令牌（用户选择，主题包不可覆盖）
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

### 4.2 强调色令牌（主题包不可覆盖）

| 令牌 | 说明 |
| --- | --- |
| `--accent` | 当前强调色 |
| `--accent-fg` | 强调色上的文字颜色 |
| `--accent-soft` | 强调色的半透明版本 |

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
| `bg-media` / `text-media` / `bg-media-shadow` | 媒体令牌 |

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
└─ theme.css       # 可选
```

`theme.json` 可以位于压缩包根目录，也可以位于任意子目录（按文件名匹配，大小写不敏感）：

```
my-theme.zip
└─ my-theme/
   ├─ theme.json
   └─ theme.css
```

如果同时存在 `theme.json` 内的 `css` 字段与同目录的 `theme.css`，两者会按顺序拼接后一起注入。

### 5.2 清单字段

| 字段 | 类型 | 必需 | 说明 |
| --- | --- | --- | --- |
| `schemaVersion` | `1` | 否 | 省略时按 `1` 处理；其他值会被拒绝 |
| `id` | `string` | 是 | 稳定标识；小写，匹配 `^[a-z0-9][a-z0-9._-]*$`，最长 64；`default` 为保留值 |
| `name` | `string` | 是 | 显示名称，最长 80 |
| `author` | `string` | 否 | 作者，最长 80；安装前会展示 |
| `version` | `string` | 否 | 版本号，最长 80 |
| `description` | `string` | 否 | 描述，最长 512 |
| `homepage` | `string` | 否 | 主页链接，最长 2048；安装前可点击打开 |
| `variants` | `object` | 是 | 至少包含 `light` 或 `dark` 之一 |
| `variants.light` | `object` | 否 | 浅色令牌集合，不能为空对象 |
| `variants.dark` | `object` | 否 | 暗色令牌集合，不能为空对象 |
| `css` | `string` | 否 | 自定义 CSS，最大 256 KiB |

### 5.3 `variants` 与模式回退

- 只提供 `dark` 的主题包：启用时会自动切换到暗色模式。
- 只提供 `light` 的主题包：启用时会自动切换到浅色模式。
- 两者都提供：保持用户当前模式。
- 如果用户在启用后手动切换到主题包不支持的模式，会回退使用另一个可用变体的令牌，界面不会崩溃。

### 5.4 令牌值

- 每个值必须是非空字符串。
- 值会通过 CSSOM 的 `setProperty` 写入，不会做字符串拼接，因此不存在 CSS 注入问题。
- 建议使用合法 CSS 颜色或 `color-mix()`；无效值会被浏览器忽略。

### 5.5 校验与限制

| 项目 | 限制 |
| --- | --- |
| 清单 JSON | 必须是对象 |
| `schemaVersion` | 目前只支持 `1` |
| `id` | 必填，格式见上；不能是 `default` |
| `name` | 必填，非空，最长 80 |
| 令牌名 | 必须在白名单内 |
| 令牌值 | 必须是非空字符串 |
| 变体 | `light` / `dark` 至少一个，且每个变体不能为空 |
| CSS | 字符串，最大 256 KiB |
| 单个文件大小 | 最大 8 MiB |
| ZIP 压缩方式 | 仅 store（0）与 deflate（8）；不支持 zip64 |

### 5.6 完整示例

`theme.json`：

```json
{
  "schemaVersion": 1,
  "id": "midnight-ink",
  "name": "Midnight Ink",
  "author": "Example Author",
  "version": "1.0.0",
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

### 5.7 制作步骤

1. 新建目录，例如 `midnight-ink/`。
2. 创建 `theme.json`，填写 `id`、`name`、`variants`。
3. 如果需要额外样式，创建 `theme.css`，并尽量用 `html[data-theme="你的-id"]` 限定作用范围。
4. 将两个文件打包为 `midnight-ink.zip`，或直接使用 `theme.json`。
5. 打开 **设置 → 外观 → 管理主题 → 安装主题包**，选择文件并确认安全提示。
6. 在浅色和暗色模式下分别检查文字对比度、按钮、菜单、播放页与设置页。

可参考完整示例：[`example/themes/apple-music/`](../example/themes/apple-music/)。打包脚本见 [`example/themes/package.py`](../example/themes/package.py)。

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
  → 校验 schema、id、name、令牌、CSS 大小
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
- 激活内置主题不会删除已安装的主题包，只是不再应用它们。
- 切换强调色不会取消当前主题包；强调色始终由用户控制。

### 7.4 删除

- 删除非当前主题：只从列表移除。
- 删除当前主题：立即回到内置主题。
- 删除操作需要二次确认。

### 7.5 启动恢复

应用启动时：

1. `index.html` 的预启动脚本先根据 `welkin-theme` / `welkin-accent` 设置首屏配色。
2. Pinia 主题 store 读取 `welkin-theme-pack` 与 `welkin-theme-packs`。
3. 如果当前主题包仍然存在，则应用其令牌与 CSS；否则回退到内置主题并修正存储值。

> 由于首屏脚本只读取内置主题与强调色，使用主题包时可能会看到极短暂的内置配色，随后被主题包覆盖。

---

## 8. 存储与持久化

| 键 | 内容 | 说明 |
| --- | --- | --- |
| `welkin-theme` | `"light"` / `"dark"` | 旧键，保持兼容 |
| `welkin-accent` | 强调色 id | 旧键，保持兼容 |
| `welkin-theme-pack` | 当前主题包 id 或 `"default"` | 新增 |
| `welkin-theme-packs` | 已安装主题包清单数组的 JSON | 新增 |

说明：

- 所有外观设置都是 **设备本地** 的，不写入同步 profile。
- 主题包包含 CSS 时会占用较多空间；`localStorage` 写入失败会被静默忽略，当前会话仍然可用，但重启后可能丢失。若安装大量大体积主题包，建议删除不用的主题。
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
const DEFAULT_THEME_ID = "default";

const THEME_MODE_STORAGE_KEY = "welkin-theme";
const ACCENT_STORAGE_KEY = "welkin-accent";
const THEME_PACK_STORAGE_KEY = "welkin-theme-pack";
const THEME_PACKS_STORAGE_KEY = "welkin-theme-packs";

function isAccent(value: unknown): value is Accent;
function readStoredThemeMode(): ThemeMode;
function readStoredAccent(): Accent;
function readStoredThemeId(): string;

function parseThemeManifest(raw: unknown): ThemeManifest;
function parseThemeManifestJson(text: string): ThemeManifest;
function themeSupportsMode(theme: ThemeManifest, mode: ThemeMode): boolean;
function themeTokensForMode(theme: ThemeManifest, mode: ThemeMode): ThemeTokens | undefined;

function applyThemeAppearance(appearance: ThemeAppearance, root?: HTMLElement): void;
```

`ThemeManifest` 结构：

```ts
interface ThemeManifest {
  schemaVersion: 1;
  id: string;
  name: string;
  author?: string;
  version?: string;
  description?: string;
  homepage?: string;
  variants: {
    light?: Partial<Record<ThemeToken, string>>;
    dark?: Partial<Record<ThemeToken, string>>;
  };
  css?: string;
}
```

### 9.3 `src/lib/themePack.ts`

```ts
function readThemePackFile(file: File): Promise<ThemeManifest>;
```

- `.json`：直接读取并校验。
- `.zip`：读取中央目录，解压 `theme.json` 与可选的 `theme.css`，支持 store 与 deflate。
- 依赖平台提供 `DecompressionStream("deflate-raw")`；不支持时会返回可读错误。

### 9.4 `src/stores/theme.ts`

```ts
const theme = useThemeStore();

theme.mode;            // "light" | "dark"
theme.accent;          // Accent
theme.packs;           // ThemeManifest[]
theme.activeId;        // 当前主题包 id 或 "default"
theme.activePack;      // 当前主题包或 null
theme.isDefaultActive; // 是否使用内置主题

theme.installPack(manifest, activate?); // 安装 / 覆盖
theme.uninstallPack(id);                // 删除
theme.activatePack(id);                 // 激活
theme.useDefaultTheme();                // 回到内置主题
theme.apply();                          // 手动重新应用
```

### 9.5 新增一个主题令牌

如果现有令牌无法表达新的语义：

1. 在 `src/style.css` 中为 `:root` 和 `.dark` 增加默认值。
2. 在 `@theme inline` 中增加 Tailwind 映射（如需要工具类）。
3. 在 `src/lib/theme.ts` 的 `THEME_TOKEN_NAMES` 中加入令牌名，使其可被主题包覆盖。
4. 在组件中使用 `var(--your-token)` 或对应工具类。
5. 更新本文档的令牌表。

> 注意：组件令牌与媒体令牌故意不加入 `THEME_TOKEN_NAMES`，以免主题包破坏组件一致性。

### 9.6 新增一个强调色

1. 在 `src/lib/theme.ts` 的 `Accent` 类型与 `accents` 数组中加入 id、色值、前景色、i18n key。
2. 在 `src/style.css` 中加入 `html[data-accent="your-id"] { ... }`。
3. 在 `src/i18n.ts` 的中英文 `accent` 块中加入名称。
4. 更新 `index.html` 首屏脚本中的强调色规则（如需要）。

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
- 确认文件不超过 8 MiB。
- 某些旧版 WebView 可能不支持 `DecompressionStream("deflate-raw")`，此时请改用 `.json` 主题包。

### 主题已启用但颜色没变

- 确认主题包为该模式提供了 `variants.light` / `variants.dark`；否则会回退到另一个变体。
- 确认令牌名拼写正确；拼错的令牌会导致安装失败，而不是静默忽略。
- 检查是否有自定义 CSS 覆盖了目标元素。

### 自定义 CSS 影响了其他主题

- 使用 `html[data-theme="your-id"]` 限定选择器。
- 避免全局 `*`、`body`、`:root` 等无作用域选择器。

### 重启后主题丢失

- `localStorage` 可能因隐私模式、存储配额或手动清理而不可用。
- 主题包越大，越容易触及配额；可删除不用的主题包后重新安装。

### 首屏短暂显示内置配色

这是预期行为：`index.html` 的预启动脚本只读取内置主题与强调色，主题包令牌会在 Vue 启动后应用。

---

## 11. 安全声明

主题包是第三方内容。Welkin 会校验清单结构，但 **无法审核 CSS 的实际行为**。请只安装来自可信来源的主题包，并在安装前阅读作者信息与警告。

主题包不能：

- 执行 JavaScript
- 覆盖用户的强调色
- 写入跨设备同步的 profile
- 在未确认的情况下被安装

主题包可以：

- 覆盖语义颜色令牌
- 注入自定义 CSS
- 通过 CSS 加载外部资源（这是主要风险来源）

---

## 12. 当前限制与后续计划

已实现：

- 令牌定义与浅色 / 暗色 / 强调色体系
- 主题管理页面与设置入口
- JSON / ZIP 主题包解析、校验与安装
- 作者信息与安全警告
- 主题包 CSS 注入与清理
- 本地持久化与损坏数据容错

尚未实现：

- 主题包开发模式热重载
- 主题包市场或在线安装
- ZIP64 / 其他压缩算法
- 主题包预览图 / 截图字段
- 主题包签名或来源验证

---

## 13. 相关文档

- [README](../README.md)
- [English README](../README.en.md)
- [示例主题包：Apple Music](../example/themes/apple-music/)
- [主题包打包脚本](../example/themes/package.py)
- [许可证](../LICENSE)
