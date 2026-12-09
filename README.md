# Quality

The data quality module of Government Data: datasets read from an
organisation's sources, rules by pattern, cuts that measure them on a
schedule, quality indicators and campaigns to the people who fix the data.
It is installed beside the core, which every module requires, by quality-sdk's
update agent from a signed release.

The module runs two services (`compose.yml`): `quality-server` (this
repository's image: the API, the scheduler, and the web under `/quality`,
opened in the core's frame) and Dolt, its versioned catalog of mappings and
rules. It keeps its own PostgreSQL database and shares no code with the core:
what it needs of the core (who calls and what they may do, the core's events,
the lake's grants) it asks over the core's API.

## Layout

| Path                    | What                                                                                                                        |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `module.yaml`           | the manifest: route, menu, permissions, data, secrets                                                                       |
| `compose.yml`, `dolt/`  | the services the agent runs, and Dolt's files                                                                               |
| `Dockerfile`            | the image: `quality-server` and the built web                                                                               |
| `crates/`               | the rule language (`quality-rules-*`), the module (`quality`), its storage (`quality-store`), the server (`quality-server`) |
| `apps/web`, `packages/` | the web (SolidJS) and its packages                                                                                          |
| `tools/package.sh`      | the package a release publishes                                                                                             |

The user guide is the `docs` module, in its own repository
([government-data/docs](https://github.com/government-data/docs)).
