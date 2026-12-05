# 示例主题包

本目录存放可直接安装的 Welkin 主题包示例，同时也是制作新主题的起点。

```
example/themes/
├─ package.py              # 把每个主题文件夹打包为 .zip
├─ apple-music.zip         # Apple Music 风格主题（可直接安装）
└─ apple-music/
   ├─ theme.json           # 主题清单（颜色令牌）
   └─ theme.css            # 自定义样式
```

详细规范见 [主题系统与主题包开发指南](../../docs/theming.md)。

## Apple Music

非官方 Apple Music 风格主题，包含：

- 浅色 `#f5f5f7` / 纯白面板，暗色纯黑 / 石墨面板
- 声明 Apple 风格主题色变体：红、粉、蓝、绿、橙、紫，并包含暗色模式专用色值
- 声明 `category` 主题类别，便于在主题管理中识别
- Apple 系统字体优先（SF Pro / Helvetica Neue），回退到应用字体
- 圆角卡片、胶囊按钮、圆角菜单与浮层
- 圆角复选框 / 胶囊开关 / 圆形强调色色板 / 圆角分段控件
- 磨砂仅用于侧栏与移动端导航栏，页面标题区域保持主题背景色
- 细滚动条、Apple 风格状态色
- 去掉 Welkin 默认的直角切角与卡片角标

> 与 Apple Inc. 无任何关联。主题名仅用于描述视觉风格。

### 安装

1. 打开 **设置 → 外观 → 管理主题**。
2. 点击 **安装主题包**。
3. 选择 `example/themes/apple-music.zip`。
4. 阅读作者信息与安全提示，然后确认安装。

也可以先进入 `apple-music/`，把 `theme.json` 与 `theme.css` 一起压缩为 zip 后安装。
应用不接受未打包的 `theme.css`，因为单个 `.json` 清单只能通过内联 `css` 字段携带样式。

### 主题色变体

主题包在 `accents` 中声明了自己的主题色。启用该主题后，**设置 → 外观** 与主题管理页的主题色选项会从内置六色切换为：

- Apple Red（默认）
- Apple Pink
- Apple Blue
- Apple Green
- Apple Orange
- Apple Purple

每个主题包会分别记住上次选择的主题色；切回内置主题时仍使用原有的内置强调色。

### 修改与重新打包

直接编辑 `apple-music/theme.json` 或 `apple-music/theme.css`，然后在本目录运行：

```bash
python3 package.py
```

脚本会为每个包含 `theme.json` 的子目录生成同名 `.zip`，并覆盖旧文件。

## 制作自己的主题

1. 复制 `apple-music/` 为新的目录，例如 `my-theme/`。
2. 修改 `theme.json` 中的 `id`、`name`、`author`、`category` 与 `variants`。
3. 可选：在 `accents` 中声明自己的主题色变体，并用 `defaultAccent` 指定默认项。
4. 按需修改 `theme.css`，并始终用 `html[data-theme="你的-id"]` 限定选择器。
5. 运行 `python3 package.py` 生成 `my-theme.zip`。
6. 在应用内安装并分别检查浅色 / 暗色模式与每个主题色变体。

令牌白名单、字段限制与安全说明见 [主题包规范](../../docs/theming.md#5-主题包规范)。
