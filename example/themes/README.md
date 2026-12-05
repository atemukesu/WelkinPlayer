# 示例主题包

本目录存放可直接安装的 Welkin 主题包示例，同时也是制作新主题的起点。
每个子目录都有 `theme.json`（清单与颜色令牌）和可选的 `theme.css`（自定义样式），
运行 `package.py` 会把它们打包为同名 `.zip`。

```
example/themes/
├─ package.py              # 把所有主题文件夹打包为 .zip
├─ apple-music.zip         # Apple Music 风格（可直接安装）
├─ pressroom.zip           # 印刷编辑部风格
├─ vector.zip              # 现代开发工具风格
├─ clay.zip                # 温暖人文风格
├─ blackbox.zip            # 粗野主义控制面板风格
└─ <theme>/
   ├─ theme.json           # 主题清单（颜色令牌）
   └─ theme.css            # 自定义样式
```

详细规范见 [主题系统与主题包开发指南](../../docs/theming.md)。

## 内置示例

| 主题 | 类别 | 风格 | 默认主题色 |
| --- | --- | --- | --- |
| Apple Music | `music` | 系统字体、圆角卡片、磨砂侧栏 | Apple Red |
| Pressroom | `editorial` | 暖纸底色、衬线标题、朱红与裁切标记 | Vermilion |
| Vector | `developer` | 冷灰细线、等宽元数据、荧光强调色 | Signal Lime |
| Clay | `warm` | 陶土与沙色、柔和圆角、衬线标题 | Terracotta |
| Blackbox | `brutalist` | 硬边直角、粗线框、机械等宽标签 | Safety Yellow |

每个主题都声明了各自的 `category`、`accents` 与 `defaultAccent`，
并同时提供浅色 / 暗色令牌与按模式覆盖的主题色。安装后，
**设置 → 外观**、**主题管理页** 与 **首次设置向导** 都会切换为该主题声明的主题色选项。

### Apple Music

非官方 Apple Music 风格主题，包含：

- 浅色 `#f5f5f7` / 纯白面板，暗色纯黑 / 石墨面板
- Apple 风格主题色：红、粉、蓝、绿、橙、紫，并包含暗色模式专用色值
- Apple 系统字体优先（SF Pro / Helvetica Neue），回退到应用字体
- 圆角卡片、胶囊按钮、圆角菜单与浮层
- 磨砂仅用于侧栏与移动端导航栏，页面标题区域保持主题背景色
- 去掉 Welkin 默认的直角切角与卡片角标

> 与 Apple Inc. 无任何关联。主题名仅用于描述视觉风格。

### Pressroom

印刷编辑部风格：暖纸底色、衬线标题、朱红点缀与裁切标记，
像一本正在排版的杂志。浅色模式强调纸张与油墨，暗色模式转为深色印刷车间。

- 主题色：Vermilion、Ink Blue、Moss
- 衬线标题、等宽元数据、无圆角控件
- 浮层使用实线边框与硬边偏移阴影

### Vector

现代开发工具风格：冷灰底色、细线边框、等宽元数据与克制的荧光强调色，
像一款为工程师打磨的桌面工具。

- 主题色：Signal Lime、Ice、Ember
- 轻微渐变背景、细线卡片、较小圆角
- 侧栏与移动端导航使用低饱和磨砂

### Clay

温暖人文风格：陶土与沙色、柔和圆角、衬线标题和奶油般的层次，
像午后工作室里的一张唱片。

- 主题色：Terracotta、Saffron、Sage
- 大圆角卡片、胶囊按钮与圆形色板
- 柔和的径向暖光背景

### Blackbox

粗野主义风格：硬边直角、粗线框、机械等宽标签与安全黄，
像一块直接用马克笔标注的控制面板。

- 主题色：Safety Yellow、Cobalt、Alarm Red
- 零圆角、硬边偏移阴影、加粗大写标题
- 实色导航与更粗的滚动条

## 安装

1. 打开 **设置 → 外观 → 管理主题**。
2. 点击 **安装主题包**。
3. 选择本目录下的任意 `.zip`。
4. 阅读作者信息与安全提示，然后确认安装。

也可以先进入某个主题目录，把 `theme.json` 与 `theme.css` 一起压缩为 zip 后安装。
应用不接受未打包的 `theme.css`，因为单个 `.json` 清单只能通过内联 `css` 字段携带样式。

### 主题色变体

主题包在 `accents` 中声明了自己的主题色。启用该主题后，主题色选项会从内置六色
切换为该主题声明的变体。每个主题包会分别记住上次选择的主题色；
切回内置主题时仍使用用户原有的内置强调色。

## 开发模式热重载

在开发构建中（`pnpm dev` 或 `pnpm tauri dev`），不需要反复打包和安装：

1. 打开 **设置 → 外观 → 管理主题**，找到 **开发热重载** 面板。
2. 从下拉列表选择本目录下的主题（会自动扫描 `example/themes/*`）。
3. 点击 **开始热重载**，然后直接编辑对应的 `theme.json` 或 `theme.css`。
4. 保存后应用会自动重新校验并应用；中途写坏 JSON 时会保留上一次有效预览。

需要开发仓库外的主题目录时，通过环境变量追加：

```bash
WELKIN_THEME_DEV_DIRS="$HOME/themes" pnpm tauri dev
```

多个目录用系统路径分隔符分隔（Linux / macOS 为 `:`，Windows 为 `;`）。
热重载只在开发模式可用；发布前仍需运行 `package.py` 打包并通过安装流程验证。

## 修改与重新打包

直接编辑对应目录下的 `theme.json` 或 `theme.css`，然后在本目录运行：

```bash
python3 package.py
```

脚本会为每个包含 `theme.json` 的子目录生成同名 `.zip`，并覆盖旧文件。

## 制作自己的主题

1. 复制任意示例目录为新的目录，例如 `my-theme/`。
2. 修改 `theme.json` 中的 `id`、`name`、`author`、`category` 与 `variants`。
3. 可选：在 `accents` 中声明自己的主题色变体，并用 `defaultAccent` 指定默认项。
4. 按需修改 `theme.css`，并始终用 `html[data-theme="你的-id"]` 限定选择器。
5. 运行 `python3 package.py` 生成 `my-theme.zip`。
6. 在应用内安装并分别检查浅色 / 暗色模式与每个主题色变体。

令牌白名单、字段限制与安全说明见 [主题包规范](../../docs/theming.md#5-主题包规范)。
