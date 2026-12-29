"""Refresh the bundled material names and pinned Mojang assets when updating Pumpkin."""

import hashlib
import json
import sys
from pathlib import Path
from urllib.request import urlopen

assets = Path(sys.argv[1])  # Path to the matching Pumpkin checkout's assets/ directory.
output = Path(__file__).resolve().parents[1] / 'assets' / 'materials'


def fetch(url, sha1=None):
    with urlopen(url, timeout=20) as response:
        data = response.read(8 * 1024 * 1024)
    if sha1 and hashlib.sha1(data).hexdigest() != sha1:
        raise ValueError(f'Invalid asset hash for {url}')
    return json.loads(data)


def local(filename):
    return json.loads((assets / filename).read_text(encoding='utf-8'))


version = local('game_version.json')['id']
manifest = fetch('https://piston-meta.mojang.com/mc/game/version_manifest_v2.json')
info = next(entry for entry in manifest['versions'] if entry['id'] == version)
index = fetch(info['url'], info['sha1'])['assetIndex']
objects = fetch(index['url'], index['sha1'])['objects']
languages = {
    locale: objects[f'minecraft/lang/{locale}.json']
    for locale in ('zh_cn', 'zh_tw', 'zh_hk')
}
digest = languages['zh_cn']['hash']
zh = fetch(f'https://resources.download.minecraft.net/{digest[:2]}/{digest}', digest)
en = local('en_us_java.json')  # English ships inside the client, outside the asset index.

# Keep both entries when the item and crop have distinct names (e.g. wheat).
materials = {(b['name'], b['translation_key']) for b in local('blocks.json')['blocks']}
for name, item in local('items.json').items():
    materials.add((name, item['components']['minecraft:item_name']['translate']))

with (output / 'vanilla.tsv').open('w', encoding='utf-8', newline='\n') as f:
    for name, key in sorted(materials):
        if any(c in (en[key] + zh[key]) for c in '\r\n\t'):
            raise ValueError(key)
        print(name, key, en[key], zh[key], sep='\t', file=f)
(output / 'mojang.json').write_text(
    json.dumps({'version': version, 'languages': languages}, indent=2) + '\n',
    encoding='utf-8',
)
