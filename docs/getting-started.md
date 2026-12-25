# Primeiros passos

Este guia leva uma pessoa nova do download à desinstalação, só com o que existe hoje. Os pré-lançamentos de desenvolvimento ([ADR 0025](adr/0025-semver-dev-prereleases-until-first-installer.md)) trazem tag e notas, **sem binário e sem instalador**: cada release em [Releases](https://github.com/n33miaz/ai-develop-setup/releases) diz "tag and notes only, no binary yet". Por isso não há ainda um download pronto para instalar com um clique. O fluxo previsto para o instalador está em [installer.md](installer.md) e o que já funciona fica abaixo.

Requisitos: Windows 10 ou 11 x64 e as ferramentas da seção [Pré-requisitos do README](../README.md#pré-requisitos).

## 1. Baixar

Não há pacote para baixar. Obtenha o código e compile:

```powershell
git clone https://github.com/n33miaz/ai-develop-setup.git
cd ai-develop-setup
git checkout develop
```

Para fixar uma versão, use uma tag de pré-lançamento (`git tag --list "v0.1.0-dev.*"`).

## 2. Conferir

A conferência do pacote (manifesto assinado e SHA-256 de cada arquivo) existe no lançador ([Conferência do pacote](installer.md#conferência-do-pacote)), que traz embutida a chave pública de lançamento. O workflow `release-draft.yml` assina o manifesto, mas nenhuma versão assinada foi publicada. Quando houver uma, não pule a conferência da assinatura: siga [Verificação de uma publicação](release-verification.md). Hoje, confira o código pelo próprio Git e rode os testes:

```powershell
cargo test --locked
python tools/check_deps.py check
```

## 3. Instalar

Compile o lançador e veja primeiro a simulação, que não grava nada. Os comandos de gravação exigem `--consent` e `LOCALAPPDATA` absoluta ([sequência completa](installer.md#sequência-de-comandos)):

```powershell
cargo build -p ads-launcher --release -j 2
.\target\release\ads-launcher.exe --installer-plan
.\target\release\ads-launcher.exe --installer-apply --dry-run
.\target\release\ads-launcher.exe --installer-apply --consent
```

Sem `--package`, a instalação cria só a pasta do produto em `%LOCALAPPDATA%`, as pastas privadas e as pastas de perfil de conta, e confere o PowerShell e o estado das ferramentas de IA; não copia o programa. Com `--package <pasta>`, ela também instala a versão do pacote e cria o atalho do menu Iniciar. Detalhes em [Passos disponíveis](installer.md#passos-disponíveis).

## 4. Primeira execução

O lançador nunca abre credencial nem faz login ou logout: ele só pergunta o status às ferramentas de IA instaladas (`claude auth status`, `codex login status`). Entre nelas pelo login da própria ferramenta, antes de abrir uma sessão.

Para medir a prontidão do daemon: `ads-launcher --check-ready <segundos>`. Para conferir o PowerShell: `ads-launcher --powershell-check`. No Windows, o lançador também abre a casca desktop ([README do lançador](../crates/launcher/README.md)).

Para ver a interface sem o daemon, com dados de exemplo, siga [Ver em 2 minutos](../README.md#ver-em-2-minutos).

## 5. Abrir uma sessão

Siga [Abrir Claude ou Codex no navegador](../crates/daemon/README.md#abrir-claude-ou-codex-no-navegador): inicie o host de terminais, escreva o `harnesses.toml` fora do repositório com o caminho absoluto de um `.exe` e abra a sessão pela interface. Depois de conectada, a lista de sessões e o terminal estão descritos no [cliente da interface](../ui/README.md).

## 6. Adicionar uma tarefa

Na interface, abra **Fila de tarefas** ([cliente](../ui/README.md#fila-de-tarefas-e-aprovações)), clique em **Consultar** e, se a fila ainda não existir, em **Criar fila**. Com a fila criada, preencha **Texto da tarefa**, escolha **Pasta de trabalho** e **Ferramenta** e clique em **Adicionar tarefa**. A fila nasce parada: a tarefa espera até você clicar em **Ligar fila**.

Os comandos (`queue.create`, `queue.get`, `queue.add`, `queue.start`, `queue.stop`) estão em [Fila de tarefas](../crates/daemon/README.md#fila-de-tarefas). Ações destrutivas em arquivos passam pelas [aprovações do portão](../crates/daemon/README.md#aprovações-do-portão). O estado de cada módulo está em [modules.md](modules.md).

## 7. Desinstalar

Veja o que seria removido e depois remova. O comando só apaga o que o instalador registrou:

```powershell
.\target\release\ads-launcher.exe --uninstall-plan
.\target\release\ads-launcher.exe --uninstall-apply --consent
```

Ele não toca nas pastas das ferramentas de IA nem nos seus arquivos, e preserva as pastas de dados (incluindo as de perfil de conta). O código de saída 1 indica que o passo do atalho deixou a pasta de instalação bloqueada ([estado de cada fatia](installer.md#estado-de-cada-fatia)); leia o relatório JSON impresso. Veja [Aplicação da desinstalação](../crates/launcher/README.md#aplicação-da-desinstalação).

## Se algo falhar

- O [roteiro de teste em PC limpo](clean-pc-test.md) mostra os mesmos passos num ambiente descartável.
- Os riscos conhecidos estão em [risks.md](risks.md); vulnerabilidades, em [SECURITY.md](../SECURITY.md).
