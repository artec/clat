import { expect, test } from 'bun:test';
import { bashResources, powershellResources, updateInstallers } from './i18n-installers';
import {readFileSync} from 'node:fs';
import { fileURLToPath } from 'node:url';

function shellText(locale: string, key: string, parameters: string[]) {
  const script = bashResources() + '\nclat_install_locale="$1"; shift; text "$@"';
  const result = Bun.spawnSync(['bash', '-c', script, 'fixture', locale, key, ...parameters],
    { stdin: 'ignore', stdout: 'pipe', stderr: 'pipe' });
  expect(result.exitCode).toBe(0);
  return result.stdout.toString();
}
test('user installers derive their translations from the authority catalogs', () => {
  updateInstallers(true);
  expect(powershellResources()).toContain('zh-Hant');
  expect(powershellResources()).not.toContain('Invoke-Expression');
});
test('standalone shell installer translates three languages and never interprets parameter text', () => {
  expect(shellText('en', 'installer.done', [])).toBe('done');
  expect(shellText('zh-Hans', 'installer.done', [])).toBe('完成');
  expect(shellText('zh-Hant', 'installer.installed', ['bin', '{dest}$(whoami)', 'dest', '/原始路径'])).toBe('已將 {dest}$(whoami) 安裝至 /原始路径');
});
test('PowerShell installer retains one complete program after generated resources',()=>{
  const source=readFileSync(new URL('../install.ps1',import.meta.url),'utf8').replaceAll('\r\n','\n');
  for(const name of ['Get-Target','Install-Binary','Get-LatestReleaseTag','Install-FromRelease'])expect(source.match(new RegExp('^function '+name+'\\b','gm'))).toHaveLength(1);
  expect(source).toContain("zh(-Hans|-Hant|-CN|-SG|-TW|-HK|-MO)?)$') {");
  expect(source.indexOf('$problem = Text')).toBeLessThan(source.indexOf('function Get-Target'));
});

function shellInstall(missing: 'release' | 'archive' | 'checksum') {
  const fixture = `
    uname() { case "$1" in -s) echo Darwin ;; -m) echo arm64 ;; esac; }
    curl() {
      case "\${!#}" in
        https://github.com/artec/clat/releases/latest)
          if [ "$MISSING" != release ]; then
            printf '%s' https://github.com/artec/clat/releases/tag/v2.4.6
          else
            return 22
          fi ;;
        *.sha256) return 22 ;;
        *.tar.gz) [ "$MISSING" != archive ] ;;
        *) return 22 ;;
      esac
    }
    cargo() { echo 'unexpected toolchain invocation'; }
    winget() { echo 'unexpected toolchain invocation'; }
    source "$INSTALLER" --lang en
  `;
  return Bun.spawnSync(['bash', '-c', fixture], {
    env: {
      ...process.env,
      INSTALLER: fileURLToPath(new URL('../install.sh', import.meta.url)),
      MISSING: missing,
    },
  });
}

test('macOS release discovery reaches the arm64 asset without the GitHub API', () => {
  const result = shellInstall('checksum');
  expect(result.exitCode).toBe(1);
  expect(result.stdout.toString()).toContain('clat-v2.4.6-aarch64-apple-darwin.tar.gz');
  expect(result.stderr.toString()).toContain('checksum');
  expect(result.stdout.toString()).not.toContain('unexpected toolchain invocation');
});

for (const missing of ['release', 'archive'] as const) {
  test(`macOS stops when the ${missing} is unavailable`, () => {
    const result = shellInstall(missing);
    expect(result.exitCode).toBe(1);
    expect(result.stderr.toString()).toContain('Could not download the prebuilt package for aarch64-apple-darwin');
    expect(result.stdout.toString()).not.toContain('unexpected toolchain invocation');
    expect(result.stdout.toString()).not.toContain('done');
  });
}

const powershell = Bun.which('pwsh') ?? Bun.which('powershell');

// Spawning PowerShell is an external-process cold start: the interpreter
// needs roughly 5-8s on a loaded CI runner, which overruns bun's implicit 5s
// per-test budget and turns a green installer path into a red that says
// nothing about the installer. Bound the wait explicitly; the assertion
// itself still fails fast when the installer misbehaves.
const POWERSHELL_COLD_START_BUDGET_MS = 60_000;

test.skipIf(!powershell)('Windows stops when the prebuilt release is unavailable', () => {
  const result = Bun.spawnSync([powershell!, '-NoProfile', '-NonInteractive', '-Command', `
    $env:PROCESSOR_ARCHITECTURE = 'AMD64'
    function Invoke-WebRequest { throw 'HTTP 403' }
    function cargo { 'unexpected toolchain invocation' }
    function winget { 'unexpected toolchain invocation' }
    & $env:CLAT_TEST_INSTALLER -Lang en
  `], {
    env: { ...process.env, CLAT_TEST_INSTALLER: fileURLToPath(new URL('../install.ps1', import.meta.url)) },
  });
  expect(result.exitCode).toBe(1);
  expect(result.stdout.toString()).toContain('Could not download the prebuilt package for x86_64-pc-windows-msvc');
  expect(result.stdout.toString()).not.toContain('unexpected toolchain invocation');
  expect(result.stdout.toString()).not.toContain('done');
}, POWERSHELL_COLD_START_BUDGET_MS);
