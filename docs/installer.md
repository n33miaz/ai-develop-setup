# Instalador v0.1.0

Este documento descreve o fluxo de instalação num PC novo definido pela [ADR 0029](adr/0029-installer-v0-1-0.md) e diz, fatia por fatia, o que já existe e o que falta. A ADR ainda é uma proposta que aguarda aceite do mantenedor: o que está em "Fluxo previsto" é o plano, não comportamento disponível. Hoje não há pacote instalável, programa de instalação nem desinstalador.

## Escopo

Windows 10/11 x64, instalação por usuário, sem administrador. Ficam para depois: macOS e Linux, assinatura de código do instalador, relé e PWA remotos, atualização automática iniciada pelo instalador, instalação para todos os usuários e outras ferramentas de IA além das já adaptadas. Sem certificado de código, o Windows pode avisar sobre o instalador; o manifesto assinado protege o conteúdo, não esse aviso.

## Fluxo previsto

1. **Baixar e conferir.** O instalador baixa o pacote gerado pelo CI e confere o manifesto assinado e o SHA-256 de cada arquivo ([ADR 0015](adr/0015-ci-built-artifact-with-verified-self-update.md)). Sem conferência, não instala.
2. **Instalar.** Descompacta em `%LOCALAPPDATA%`, na pasta da versão, grava o ponteiro de versão atual de forma atômica, cria o atalho no menu Iniciar e inicia o lançador. Se a instalação for interrompida, a versão anterior e o ponteiro atômico permitem voltar.
3. **Primeiro uso.** Cria a pasta privada do produto, o cofre do sistema ([ADR 0026](adr/0026-operating-system-vault.md)) e as pastas de perfil de conta ([ADR 0022](adr/0022-account-profile-folders-and-automatic-switching.md)). Detecta as ferramentas de IA instaladas só pelo comando de status delas; nunca abre credencial e nunca faz login nem logout (C1).
4. **Desinstalar.** Remove só as pastas do produto e o atalho criado por ele, por caminho literal conferido. Não toca nas pastas das ferramentas de IA nem nos arquivos do usuário.
5. **Organização de arquivos.** O dono escolhe uma pasta; o produto faz o backup, gera um plano (dry-run) com cada movimento, pede autorização item a item pelo portão de ações destrutivas e confere de novo depois de executar (R6). Nada fora da pasta escolhida; nada apagado, só movido.

Os parâmetros (origem do pacote, pasta de instalação, atalhos, organização de arquivos ligada ou não) ficarão em `defaults/installer.toml`, que ainda não existe.

## Estado de cada fatia

| Fatia | Estado |
|---|---|
| Pacote e manifesto assinado no CI | Não existe. O workflow `prerelease.yml` publica pré-lançamentos numerados ([ADR 0025](adr/0025-semver-dev-prereleases-until-first-installer.md)), mas não há pacote instalável nem manifesto assinado. |
| Programa de instalação por usuário | Não existe. O lançador (`ads-launcher`) supervisiona daemon, host e casca, mas a troca de versão, o ponteiro atômico e o rollback dependem da entrega de atualização da ADR 0015. |
| Desinstalação segura | Não existe. |
| Primeiro uso (pastas, cofre, detecção por status) | Existem peças isoladas: `ads-private-dir` (pastas privadas), o adaptador do cofre do Windows e o adaptador de cada ferramenta com consulta de status. Não há um passo de primeiro uso que as componha. |
| Organização de arquivos com plano, backup e autorização | Existem o portão de ações destrutivas e o executor de arquivos (`ads-adapter-fs`). Não há o fluxo de plano, backup e autorização por item sobre uma pasta escolhida. |
| Teste em PC limpo | Existe só o roteiro manual: [clean-pc-test.md](clean-pc-test.md) e `tools/sandbox/clean-pc-install.wsb` (rede desligada, pasta de entrada somente leitura), com teste da configuração em `tools/test_sandbox_config.py`. O job do CI em runner Windows limpo não existe. |

## Teste em PC limpo

A ADR prevê dois caminhos para provar que o fluxo funciona sem depender da máquina do mantenedor:

- **Job do CI** em runner Windows limpo: instalar, iniciar, consultar a saúde do daemon, atualizar e desinstalar; falha se sobrar arquivo do produto ou se algo fora das pastas do produto mudar. Ainda não existe.
- **Roteiro de Windows Sandbox**: repete o mesmo caminho num PC descartável. O roteiro e o `.wsb` existem, mas as etapas de instalação, saúde e remoção só podem ser executadas quando os artefatos correspondentes forem publicados. A etapa de saúde também está bloqueada: o daemon atual expõe uma API local autenticada por WebSocket, sem comando de saúde suportado.

## O que falta

- Pacote e manifesto assinado gerados pelo CI.
- Programa de instalação por usuário e desinstalação segura.
- Contrato de saúde do daemon que o instalador e o teste possam consultar.
- Passo de primeiro uso que componha pasta privada, cofre, perfis de conta e detecção por status.
- Fluxo de organização de arquivos com plano, backup e autorização por item.
- `defaults/installer.toml` com os parâmetros.
- Job do CI em runner limpo e aceite da ADR 0029 pelo mantenedor.

Medição prevista: taxa de sucesso do job de instalação limpa e tempo até o primeiro daemon saudável. Condição de reversão: se o instalador por usuário não conseguir iniciar o lançador sem administrador, a ADR é revista para um instalador de máquina com elevação explícita.
