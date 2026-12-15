// Render the local release archive from news_get, independently of the update server.
export function makeReleaseHistory(React, tr) {
  const h = React.createElement;

  function items(release) {
    return h("ul", null, ...tr(release.ru, release.en).map((text, index) =>
      h("li", {key:index}, text)));
  }

  return function ReleaseHistory({news}) {
    if (!news?.releases?.length) return null;
    const [current, ...previous] = news.releases;
    return h("section", {className:"release-history"},
      h("h3", null, tr("Что нового", "What's new"),
        h("span", null, current.version)),
      items(current),
      h("h4", null, tr("Предыдущие версии", "Previous versions")),
      ...previous.map(release =>
        h("details", {key:release.version},
          h("summary", null, tr("Версия ", "Version ") + release.version),
          items(release))));
  };
}
