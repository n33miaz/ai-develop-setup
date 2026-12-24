<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
  <img width="100%" alt="ai-develop-setup: agentes de código na sua máquina" src=".github/assets/banner-light.svg">
</picture>

[![CI](https://github.com/n33miaz/ai-develop-setup/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/n33miaz/ai-develop-setup/actions/workflows/ci.yml?query=branch%3Adevelop)
[![Versão](https://img.shields.io/github/v/release/n33miaz/ai-develop-setup?include_prereleases&label=pr%C3%A9-lan%C3%A7amento&color=bc4c00)](https://github.com/n33miaz/ai-develop-setup/releases)
[![Licença: direitos reservados](https://img.shields.io/badge/licen%C3%A7a-direitos%20reservados-bc4c00)](LICENSE)

[Ver em 2 minutos](#ver-em-2-minutos) · [Primeiros passos](docs/getting-started.md) · [Arquitetura](docs/architecture.md) · [Módulos](docs/modules.md)

</div>

**O ai-develop-setup é uma plataforma local, em construção, para quem delega trabalho de desenvolvimento a agentes de IA e
quer acompanhar tudo em um lugar só.** Um daemon em Rust, uma janela desktop em Tauri e uma interface em React rodam no seu
computador. O nome é provisório.

<img src=".github/assets/interface.webp" width="100%" alt="Interface com a caixa de tarefas, a lista de sessões e um terminal, com dados de exemplo">

<sub>Interface no modo de exemplo, sem o daemon.</sub>

## Estado

**Ainda não há versão estável nem instalador para baixar.** Os
[pré-lançamentos](https://github.com/n33miaz/ai-develop-setup/releases) trazem só a tag e as notas; para usar, é preciso
compilar o código.

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/demo-dark.svg">
  <img width="800" alt="O daemon reinicia enquanto o host continua ativo e o terminal da sessão segue imprimindo" src=".github/assets/demo-light.svg">
</picture>

<sub>Ilustração: o terminal continua ativo quando o daemon reinicia.</sub>

</div>

| Funciona hoje | Planejado ou incompleto |
|---|---|
| Abrir ferramentas de IA em terminais reais, pelo navegador ou pela janela do Windows | Instalador e pacote assinado para baixar |
| Terminais que continuam ativos quando o daemon reinicia | Abrir a sessão de uma tarefa da fila automaticamente |
| Fila de tarefas: criar, consultar, ligar, parar e adicionar tarefa pela API local | Acesso remoto pelo celular |
| Aprovação das ações destrutivas que o portão segurou | Uso, cota e orçamento reais na interface (hoje, só dados de exemplo) |
| Log de auditoria cifrado e encadeado, com a chave no cofre do Windows | Escolha automática de modelo aplicada às sessões |
| Lançador que supervisiona o daemon, os terminais e a janela | Fluxo completo fora do Windows |

O estado exato de cada parte está no [mapa de módulos](docs/modules.md), e os riscos conhecidos, em
[docs/risks.md](docs/risks.md).

## Ver em 2 minutos

Só precisa do Node.js 24 ou mais novo. Na raiz do repositório:

```bash
cd ui
npm ci
npm run dev
```

Abra `http://127.0.0.1:5173` para explorar a lista de sessões e o terminal com dados de exemplo, sem iniciar o daemon.

## Arquitetura

```mermaid
flowchart LR
    ui["Interface<br/>janela ou navegador"] <-->|"WebSocket autenticado, só local"| daemon["Daemon<br/>Rust"]
    daemon <--> host["Host de terminais"]
    host <--> tool["Ferramenta de IA"]
    daemon --> log[("SQLite<br/>log cifrado")]
    daemon --> vault["Cofre do sistema"]
    launcher["Lançador"] -->|supervisiona| daemon
    launcher -->|supervisiona| host
    daemon -.->|previsto| remote["Acesso remoto"]
```

O host de terminais é um processo separado: por isso as sessões sobrevivem a um reinício do daemon. Os canais e as
fronteiras de confiança estão em [docs/architecture.md](docs/architecture.md), e os motivos, nas
[decisões de arquitetura](docs/adr/README.md).

## Pré-requisitos

O fluxo completo usa ConPTY, no Windows 10 ou 11.

| Ferramenta | Versão ou requisito | Referência |
|---|---|---|
| Rust via rustup | 1.96.0, escolhida pelo repositório | [rust-toolchain.toml](rust-toolchain.toml) |
| Build Tools do MSVC | Ferramentas C++ do Windows, para o linker e o SQLite embutido | [Cargo.toml](Cargo.toml) |
| Node.js com npm | Mínimo 24; o desenvolvimento da interface usa a versão de [ui/.node-version](ui/.node-version) | [ui/package.json](ui/package.json) |
| Python | 3.11 ou mais novo, para as verificações do repositório | [tools/check_deps.py](tools/check_deps.py) |
| Bash | Git Bash no Windows, para o hook de commit | [.githooks/commit-msg](.githooks/commit-msg) |
| Ferramenta de IA de linha de comando | Só para abrir um terminal real | [README do daemon](crates/daemon/README.md) |

## Rodar completo

1. Siga o [README do daemon](crates/daemon/README.md) para abrir uma ferramenta em um terminal real pelo navegador.
2. Para o caminho inteiro, da compilação à desinstalação, veja os [primeiros passos](docs/getting-started.md).

## Configuração

| Onde | O que define |
|---|---|
| `harnesses.toml`, fora do repositório | Ferramentas que podem ser abertas e pastas de trabalho ([guia](crates/daemon/README.md)) |
| [defaults/](defaults) | Valores padrão da política do produto |
| Variáveis `VITE_CORE_*` | Interface: sessões, pasta e limites ([guia](ui/README.md)) |

## Testes

| Pasta | Comandos | O que cobre |
|---|---|---|
| Raiz | `cargo test --locked` e `python tools/check_deps.py check` | Testes Rust dos membros padrão, sem a janela Tauri, e regras do repositório |
| `contracts/` | `npm ci --ignore-scripts` e `npm test` | Ferramentas de contratos |
| `ui/` | `npm ci --ignore-scripts` e `npm test` | Interface |

O [CI](.github/workflows/ci.yml) acrescenta os jobs do Windows: janela, terminais, arquivos, armazenamento, cofre e
lançador. Em pull requests, ele roda só os jobs das partes alteradas; na `develop`, todos. O
[Clean PC](.github/workflows/clean-pc.yml) confere a instalação e a desinstalação em um perfil temporário
([roteiro](docs/clean-pc-test.md)).

## Contribuir e segurança

- [Guia de contribuição](CONTRIBUTING.md), [regras do repositório](AGENTS.md) e
  [evidência de entrega](docs/delivery-evidence.md).
- Para relatar uma vulnerabilidade, siga a [política de segurança](SECURITY.md).

## Licença

Código à vista, com direitos reservados: você pode ler, estudar e avaliar, mas usar, copiar, modificar ou distribuir exige
licença comercial escrita. Não é software livre nem open source. O texto completo está em [LICENSE](LICENSE); a versão em
português prevalece.
