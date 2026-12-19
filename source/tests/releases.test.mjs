import {test} from "node:test";
import assert from "node:assert/strict";
import {existsSync, readFileSync} from "node:fs";

const sourceFile = path => new URL("../" + path, import.meta.url);
const read = path => readFileSync(sourceFile(path), "utf8");

test("Updates includes this release and keeps bilingual history in descending order", () => {
  const {version} = JSON.parse(read("src-tauri/tauri.conf.json"));
  const releases = JSON.parse(read("releases.json"));
  const versions = releases.map(r => r.version);
  assert.equal(versions[0], version, "Add the current version to source/releases.json");
  assert.equal(read("src-tauri/Cargo.toml").match(/^version = "(.+)"/m)[1], version);
  // Packaging scripts are only available in local release workspaces.
  if (existsSync(sourceFile("installer/island.nsi"))) {
    assert.ok(read("installer/island.nsi").includes('PRODUCT_VERSION "' + version + '"'));
  }
  if (existsSync(sourceFile("build-release.ps1"))) {
    assert.ok(read("build-release.ps1").includes("Island-" + version + "-Setup.exe"));
  }
  assert.deepEqual(versions, [...new Set(versions)].sort((a,b)=>b.localeCompare(a,"en",{numeric:true})));
  for (const previous of ["1.3.1","1.3.0","1.2.0"]) assert.ok(versions.includes(previous));
  for (const release of releases) {
    assert.match(release.version, /^\d+\.\d+\.\d+$/);
    assert.ok(release.en.length > 0);
    assert.equal(release.en.length, release.ru.length);
    assert.ok([...release.en, ...release.ru].every(item => item.trim().length > 0));
  }
});
