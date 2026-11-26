# GetNotic 浏览器扩展

GetNotic 浏览器扩展 `0.3.6` 只向桌面端「网络笔记」提交当前链接。网页抓取、音视频下载和笔记保存均由桌面应用负责。

## 安装和更新

1. 打开 Chrome 的 `chrome://extensions` 或 Edge 的 `edge://extensions`，开启「开发者模式」。
2. 点「加载已解压的扩展程序」，选择源码里的 `getnotic-rs/browser-capture` 目录，也就是包含 [`manifest.json`](manifest.json) 的目录。
3. 扩展目录更新后，在 **GetNotic Browser Capture** 的扩展卡片上点「重新加载」。

## 使用

启动 GetNotic，打开目标网页，再点击浏览器工具栏里的 **GetNotic Browser Capture**，选择要提交的任务。不必先打开桌面应用里的「网络笔记」页面。

| 扩展按钮 | 作用 |
|---|---|
| **抓取网页**（Capture web page） | 提交链接。由桌面端抓取网页、提取正文、下载图片并建立文本笔记，可从任务菜单导出 Markdown。 |
| **下载音视频**（Download audio / video） | 只提交当前网页的链接，由 GetNotic 的音视频队列处理。若站点需要登录，按桌面端提示授权。 |

扩展不读取网页正文、图片、Cookie 或密码，不传递浏览器登录状态。「已提交到 GetNotic」表示任务已入队，完成状态以「网络笔记」列表为准。

文章标题优先取正文标题。桌面端尝试下载公开 HTTPS 图片，失败才保留链接。导出 `笔记名.md` 时，已保存的图片会复制到同级的 `笔记名.assets/`，Markdown 使用相对路径引用。重新抓取已经完成的网页会创建新笔记，不覆盖原笔记。

若提示「无法连接 GetNotic」，请确认桌面应用支持浏览器直传且正在运行，然后重新加载扩展再试。
