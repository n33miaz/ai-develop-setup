# ai-develop-setup

[![CI](https://github.com/n33miaz/ai-develop-setup/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/n33miaz/ai-develop-setup/actions/workflows/ci.yml?query=branch%3Adevelop) [![Licença: direitos reservados](https://img.shields.io/badge/licen%C3%A7a-direitos%20reservados-blue)](LICENSE)

Codinome de uma plataforma local para delegar trabalho de desenvolvimento a agentes de IA: um daemon em Rust, uma casca Tauri e uma interface em React 19 + Vite + TypeScript. O nome comercial vem depois.

## Estado

Em construção, sem versão estável: quando o CI de uma junção na `develop` termina verde, sai um pré-lançamento de desenvolvimento ([ADR 0025](docs/adr/0025-semver-dev-prereleases-until-first-installer.md)). Já existem os contratos e os tipos gerados deles, o portão de ações destrutivas, o executor de arquivos, o host de terminais com o cliente dele no daemon, a abertura do banco local com a cifra por coluna, a API local autenticada servida pelo daemon, a interface com o cliente dela, a casca desktop no Windows conectada ao daemon e o lançador que supervisiona daemon, host e casca. No Windows, o daemon abre o log de auditoria ancorado no cofre, que guarda o diário do portão e o stream da fila, e serve os comandos de fila e de aprovações. O estado de cada módulo está em [docs/modules.md](docs/modules.md) e os riscos conhecidos em [docs/risks.md](docs/risks.md).

## Pré-requisitos

O fluxo completo de terminais usa ConPTY no Windows 10/11. O modo de exemplo é executado no navegador, e o CI também roda a suíte Rust padrão no Ubuntu.

| Ferramenta | Versão ou requisito | Referência no repositório |
|---|---|---|
| Rust via rustup | Toolchain 1.96.0, mínimo 1.96 | [rust-toolchain.toml](rust-toolchain.toml), [Cargo.toml](Cargo.toml) |
| Build Tools do MSVC | Ferramentas C++ do Windows: o Rust usa o linker delas em todos os crates, e o SQLite embutido (`rusqlite` com `bundled`) é compilado com elas | [Cargo.toml](Cargo.toml) |
| Node.js com npm | Mínimo 24, usado pelo CI de contratos. O desenvolvimento da interface e o CI dela usam a versão de [ui/.node-version](ui/.node-version) | [ui/package.json](ui/package.json), [contracts/package.json](contracts/package.json), [CI](.github/workflows/ci.yml) |
| Python | 3.11 ou mais novo (`tomllib`), para as verificações do repositório | [tools/check_deps.py](tools/check_deps.py), [CI](.github/workflows/ci.yml) |
| Bash | Git Bash no Windows para o hook e o script de commit | [.githooks/commit-msg](.githooks/commit-msg), [tools/commit-as-agent.sh](tools/commit-as-agent.sh) |
| Ferramenta de linha de comando de IA | Opcional para a demonstração. Instale uma das ferramentas compatíveis para abrir um terminal real | [README do daemon](crates/daemon/README.md) |

Para o caminho completo, do download à desinstalação, veja os [primeiros passos](docs/getting-started.md).

## Ver em 2 minutos

Na raiz do repositório, execute:

```bash
cd ui
npm ci
npm run dev
```

Abra `http://127.0.0.1:5173` em uma aba nova para explorar a lista de sessões e o terminal com dados de exemplo, sem iniciar o daemon.

## Rodar completo

Siga o [README do daemon](crates/daemon/README.md) para abrir uma ferramenta em um terminal real pelo navegador no Windows.

## Rodar os testes

Rode os comandos locais na pasta indicada.

| Pasta | Comandos | Alcance |
|---|---|---|
| Raiz | `cargo test --locked` e `python tools/check_deps.py check` | Testes Rust dos membros padrão do workspace na plataforma local (a casca Tauri fica fora desse conjunto) e verificação das regras do repositório, incluindo o grafo de dependências e o mapa de módulos. |
| `contracts/` | `npm ci --ignore-scripts` e `npm test` | Instalação das dependências fixadas e execução dos testes das ferramentas de contratos. |
| `ui/` | `npm ci --ignore-scripts` e `npm test` | Instalação das dependências fixadas e execução dos testes da interface. |

No Windows, o CI complementa essa cobertura com os jobs `shell-check` (casca Tauri e teste de conexão da janela),
`pty-windows` (sessões ConPTY e integração com o daemon), `fs-windows` (executor de arquivos, incluindo junções),
`storage-windows` (armazenamento), `vault-windows` (adaptador de cofre) e `launcher-windows` (lançador e pastas privadas).
Em PRs, o job `changes` seleciona esses jobs pelos caminhos alterados. Em todo push na `develop`, em disparos manuais ou quando o diff não está disponível, todos são selecionados.
Consulte os filtros em `changes` e os comandos nos respectivos jobs do [workflow do CI](.github/workflows/ci.yml).
O workflow [Clean PC](.github/workflows/clean-pc.yml), fora do `ci-ok`, roda os testes de [tools/clean_pc_check.py](tools/clean_pc_check.py). Quando `CLEAN_PC_INSTALL` e `CLEAN_PC_UNINSTALL` estão definidos, também instala o produto num perfil temporário, confere a saúde do daemon, desinstala e falha se sobrar arquivo do produto ou se algo fora das pastas dele mudar.

## Mapa de documentos

- [Primeiros passos](docs/getting-started.md) — do download à desinstalação, só com o que existe hoje.
- [Arquitetura local](docs/architecture.md) — processos, canais e fronteiras de confiança.
- [Cliente da interface](ui/README.md) — conexão, terminal e instalação como aplicativo.
- [Decisões de arquitetura](docs/adr/README.md) — decisões e seus estados.
- [Evidência de entrega](docs/delivery-evidence.md) — o que provar antes de dizer "pronto", "verde" ou "roda sozinho".
- [Regras do repositório](AGENTS.md) e [guia de contribuição](CONTRIBUTING.md) — regras para alterações e fluxo de branches.
- [Política de segurança](SECURITY.md) — escopo e relato de vulnerabilidades.

## Licença

Código aberto à vista, direitos reservados: o código pode ser lido, estudado e avaliado, mas usar, copiar, modificar ou distribuir exige licença comercial escrita. Não é software livre nem open source. Texto completo, com a versão em português que prevalece, em [LICENSE](LICENSE).
