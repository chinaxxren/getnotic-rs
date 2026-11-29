# GetNotic 浏览器扩展

GetNotic 浏览器扩展 `0.4.0` 向桌面端「网络笔记」提交当前链接。点击扩展时，浏览器通过 `activeTab` 临时开放当前标签页；扩展直接读取当前 HTTPS 站点的 Cookie，不会再为每个站点单独弹出授权框。扩展声明 `cookies` API 权限，但不请求对所有网站的持续访问权限。网页抓取、音视频下载和笔记保存均由桌面应用负责。

## 安装和更新

1. 打开 Chrome 的 `chrome://extensions` 或 Edge 的 `edge://extensions`，开启「开发者模式」。
2. 点「加载已解压的扩展程序」，选择源码里的 `getnotic-rs/browser-capture` 目录，也就是包含 [`manifest.json`](manifest.json) 的目录。
3. 扩展目录更新后，在 **GetNotic Browser Capture** 的扩展卡片上点「重新加载」。

## 使用

启动 GetNotic，打开目标网页，再点击浏览器工具栏里的 **GetNotic Browser Capture**，选择要提交的任务。不必先打开桌面应用里的「网络笔记」页面。

| 扩展按钮 | 作用 |
|---|---|
| **抓取网页**（Capture web page） | 提交链接和当前站点 Cookie。由桌面端抓取网页、提取正文、下载图片并建立文本笔记，可从任务菜单导出 Markdown。 |
| **下载音视频**（Download audio / video） | 提交链接和当前站点 Cookie，由 GetNotic 的音视频队列处理。 |

扩展只读取当前标签页 URL 和该 HTTPS 站点的 Cookie；用户点击扩展后仅临时获得当前页面的访问范围，不会逐站点弹出权限请求。Cookie 通过本机回环桥接交给桌面端，不会写进扩展存储或任务历史。扩展不读取网页正文、HTML、图片或密码。「已提交到 GetNotic」表示任务已入队，完成状态以「网络笔记」列表为准。若浏览器无法读取 Cookie，扩展会报错，不会悄悄按匿名任务提交。

文章标题优先取正文标题。桌面端尝试下载公开 HTTPS 图片，失败才保留链接。导出 `笔记名.md` 时，已保存的图片会复制到同级的 `笔记名.assets/`，Markdown 使用相对路径引用。重新抓取已经完成的网页会创建新笔记，不覆盖原笔记。

若提示「无法连接 GetNotic」，请确认桌面应用正在运行，然后在 `chrome://extensions` 或 `edge://extensions` 重新加载扩展再试。若网站需要登录，请确认当前浏览器标签页已登录。
