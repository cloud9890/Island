// This control stays mounted when switching Settings pages. Manual checks
// are independent of the automatic check preference.
export function makeUpdateControls(React, tr, api, listen) {
  const h = React.createElement;
  const releases = "https://github.com/cloud9890/Island/releases/latest";

  return function UpdateControls() {
    const [state, setState] = React.useState({revision:-1, phase:"idle"});
    const [localError, setLocalError] = React.useState("");
    const busy = React.useRef(false);
    const {release, phase, progress, file, error} = state;
    const apply = React.useCallback(next => {
      setState(previous => next.revision > previous.revision ? next : previous);
    }, []);

    React.useEffect(() => {
      let live = true;
      const subscription = listen("update:status", next => {
        if (live) {
          setLocalError("");
          apply(next);
        }
      });
      // Subscribe first so a completion cannot get lost between mount and read.
      subscription.then(() => api.updateStatus()).then(next => {
        if (live) apply(next);
      }).catch(reason => {
        if (live) setLocalError(String(reason));
      });
      return () => {
        live = false;
        subscription.then(stop => stop()).catch(() => {});
      };
    }, [apply]);

    async function run(action) {
      if (busy.current) return;
      busy.current = true;
      setLocalError("");
      try {
        await action();
      } catch (reason) {
        setLocalError(String(reason));
      } finally {
        // Refresh even if a WebView missed the last event.
        try { apply(await api.updateStatus()); }
        catch (reason) { setLocalError(String(reason)); }
        busy.current = false;
      }
    }

    const check = () => run(() => api.updateCheck());
    const download = () => run(() => release.kind === "signed"
      ? api.updateInstall(release.version)
      : api.updateDownload(release.version));
    const pending = (state.revision < 0 && !localError) || ["checking", "downloading", "installing"].includes(phase);
    const action = release?.kind === "signed"
      ? tr("Установить и перезапустить", "Install and restart")
      : release?.kind === "portable"
        ? tr("Скачать ZIP", "Download portable ZIP")
        : tr("Скачать установщик", "Download installer");
    const status = {
      checking: tr("Проверяю…", "Checking for updates…"),
      current: tr("Установлена последняя версия.", "You’re up to date."),
      available: tr("Доступна версия ", "Version ") + release?.version + tr("", " is available")
        + (release?.size ? " · " + (release.size / 1048576).toFixed(1) + " MiB" : ""),
      downloading: tr("Загрузка", "Downloading") + " · " + progress + "%",
      installing: tr("Установка…", "Installing…"),
      installed: tr("Обновление установлено.", "Update installed."),
      saved: tr("Файл проверен и сохранён в загрузках. ", "Verified and saved to Downloads. ")
        + (release?.kind === "portable"
          ? tr("Закройте Notch Island и распакуйте архив.", "Quit Notch Island and extract the ZIP.")
          : tr("Закройте Notch Island и запустите установщик.", "Quit Notch Island and run the installer."))
    };
    return h("div", {className:"island-updates"},
      h("div", {className:"update-actions"},
        h("button", {type:"button", disabled:pending, onClick:check}, tr("Проверить сейчас","Check now")),
        release && !file && phase !== "installed" && h("button", {
          type:"button", className:"update-primary", disabled:pending, onClick:download
        }, action),
        file && !pending && h("button", {type:"button", className:"update-primary", onClick:()=>api.openPath(file,true)},
          tr("Показать в папке","Show in folder")),
        release?.kind !== "signed" && h("button", {type:"button", className:"update-link",
          onClick:()=>api.openPath(releases)}, tr("Релизы на GitHub","GitHub releases"))
      ),
      h("div", {role:"status", "aria-live":"polite"}, status[phase]),
      (error || localError) && h("div", {role:"alert"}, error || localError),
      release?.body?.trim() && !pending && h("details", {className:"update-notes", key:release.version},
        h("summary", null, tr("Что нового в версии ", "What’s new in ") + release.version),
        h("div", null, release.body.trim())
      ),
      phase === "downloading" && h("progress", {max:100, value:progress, "aria-label":action})
    );
  };
}
