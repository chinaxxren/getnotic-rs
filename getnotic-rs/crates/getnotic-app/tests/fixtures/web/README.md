wechat_article.html preserves the actual DOM shape of a previously captured
public WeChat article fetched with the local browser-cookie session on
2026-11-28. x_article.html preserves the actual public X post DOM fetched the
same day without cookies. All article text, titles, links, image URLs, and
metadata in both files were replaced.
x_login.html and image_403.http are synthetic replay fixtures.

No cookie, account ID, page identifier, signature, or original image URL is
stored. image_200.http preserves the status/content type from a real article
image response, but its original image was replaced by a neutral 2×2 image.
Parser fixture tests do not make network requests.
