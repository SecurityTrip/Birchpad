# The online catalog

`catalog.json` is the list Plugins Admin and Plugins > Spell Checker > Download Languages...
read (ADR 0051), from this branch of the repository on GitHub. Each file is pinned by its size
and SHA-256; a plugin is a ZIP with its `plugin.toml` at the top. Add a plugin or a dictionary
with a pull request that says where it comes from and under which license.

## Additional Hunspell dictionaries

The catalog offers UTF-8 dictionaries downloaded directly from immutable upstream
revisions; their contents are not bundled in Birchpad or copied into this repository.
The respective upstream licenses apply to the downloaded dictionary data, independently
of Birchpad's license. Sources and notices:

| Catalog ID | Source / license notice |
| --- | --- |
| `de_DE` | [igerman98, UTF-8 normalization by dictionary-de](https://github.com/wooorm/dictionaries/tree/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/de), [GPL-2.0 or GPL-3.0 notice](https://github.com/wooorm/dictionaries/blob/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/de/license) |
| `fr_FR` | [Grammalecte / LibreOffice, MPL-2.0](https://github.com/LibreOffice/dictionaries/blob/79195b017e6d70151337856c59e7d13d311d6630/fr_FR/dictionaries/README_dict_fr.txt) |
| `es_ES` | [LibreOffice Spanish dictionary, GPL-3.0+, LGPL-3.0+ or MPL-1.1+](https://github.com/LibreOffice/dictionaries/blob/79195b017e6d70151337856c59e7d13d311d6630/es/README_hunspell_es.txt), [license details](https://github.com/LibreOffice/dictionaries/blob/79195b017e6d70151337856c59e7d13d311d6630/es/LICENSE.md) |
| `ru_RU` | [LibreOffice Russian dictionary, Alexander I. Lebedev, permissive license](https://github.com/LibreOffice/dictionaries/blob/79195b017e6d70151337856c59e7d13d311d6630/ru_RU/README_ru_RU.txt) |

Refresh both raw files, sizes, hashes and source notices together when updating any entry.
The `SET UTF-8` header ensures older Birchpad versions reading the same catalog can also
load these dictionaries.
