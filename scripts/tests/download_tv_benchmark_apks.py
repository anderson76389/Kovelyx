#!/usr/bin/env python3
"""Download exact, successful build artifacts for an isolated emulator comparison."""
import json
import os
from pathlib import Path
import subprocess
import time

REPO = 'anderson76389/Kovelyx'


def api(path):
    return json.loads(subprocess.check_output(['gh', 'api', f'repos/{REPO}/{path}'], text=True))


def baseline_run(base_sha, branch):
    # Documentation-only merges have no APK. Never skip a source change,
    # even if a more recent, unrelated build happens to be available.
    history = subprocess.check_output(
        ['git', 'rev-list', '--first-parent', '--max-count=12', base_sha], text=True
    ).splitlines()
    for sha in history:
        if sha != base_sha:
            paths = subprocess.check_output(
                ['git', 'diff', '--no-renames', '--name-only', '-z', sha, base_sha]
            ).split(b'\0')
            if any(path and path not in (b'.gitignore', b'README.md') and
                   not (path.startswith(b'docs/') and path.endswith(b'.md')) for path in paths):
                break
        runs = api(f'actions/workflows/build.yml/runs?head_sha={sha}&event=push&status=success')['workflow_runs']
        for run in runs:
            if run['head_branch'] == branch and run['head_sha'] == sha:
                print(f'Base {base_sha}, verified build {sha}', flush=True)
                return run
    raise RuntimeError('No successful build with identical application sources for the base')


def main():
    event = json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_text())
    pr = event['pull_request']
    assert pr['head']['repo']['full_name'] == REPO
    expected = pr['head']['sha']
    base_sha = pr['base']['sha']
    baseline = baseline_run(base_sha, pr['base']['ref'])
    proofs = {}
    for label in ('baseline', 'candidate'):
        ready = None
        for _ in range(240):
            if label == 'baseline':
                run = baseline
            else:
                runs = api('actions/workflows/build.yml/runs?event=pull_request&per_page=100')['workflow_runs']
                matching = [r for r in runs if r['head_sha'] == expected
                            and r['head_repository']['full_name'] == REPO
                            and any(p['number'] == pr['number'] for p in r['pull_requests'])]
                run = matching[0] if matching else None
            if run:
                jobs = api(f"actions/runs/{run['id']}/jobs?per_page=100")['jobs']
                tv = [j for j in jobs if j['name'] == 'Android TV - APK optimisé (identité existante)']
                if tv and tv[0]['conclusion'] == 'success':
                    ready = run
                    break
                if tv and tv[0]['conclusion'] not in (None, 'success'):
                    raise RuntimeError(f'{label} TV build failed')
            time.sleep(10)
        if not ready:
            raise RuntimeError(f'{label} exact APK not ready')
        folder = Path('/tmp/kv-benchmark-apks') / label
        subprocess.run(['gh', 'run', 'download', str(ready['id']), '--repo', REPO,
                        '--name', 'kovelyx-tv-debug', '--dir', str(folder)], check=True)
        apks = list(folder.glob('*universal*.apk'))
        assert len(apks) == 1
        tools = sorted((Path(os.environ['ANDROID_HOME']) / 'build-tools').iterdir(),
                       key=lambda p: tuple(int(n) for n in p.name.split('.') if n.isdigit()))[-1]
        subprocess.run([str(tools / 'apksigner'), 'verify', str(apks[0])], check=True)
        badging = subprocess.check_output([str(tools / 'aapt'), 'dump', 'badging', str(apks[0])], text=True)
        assert "package: name='com.kovelyx.tv.debug'" in badging
        assert 'application-debuggable' not in badging
        apks[0].rename(folder / 'app.apk')
        proofs[label] = dict(run_id=ready['id'], source_sha=ready['head_sha'])
    Path('/tmp/kv-benchmark-apks/provenance.json').write_text(json.dumps(proofs, indent=2))


if __name__ == '__main__':
    main()
