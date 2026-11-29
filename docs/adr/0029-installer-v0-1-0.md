# 0029. Installer for v0.1.0

Status: proposta; aguarda aceite do mantenedor.

## Contexto
O [ADR 0025](0025-semver-dev-prereleases-until-first-installer.md) reserva a `0.1.0` estável para o primeiro instalador entregue a outra pessoa, e o [ADR 0015](0015-ci-built-artifact-with-verified-self-update.md) já decide como o programa é gerado, conferido e trocado. Falta definir o que o instalador faz no primeiro PC, o que fica para depois e como se prova que funciona num PC limpo.

## Decisão
**O que a v0.1.0 faz** (Windows 10/11 x64, por usuário, sem administrador):
1. Baixa o pacote do CI e confere o manifesto assinado e o SHA-256 de cada arquivo (ADR 0015); sem conferência, não instala.
2. Descompacta em `%LOCALAPPDATA%` na pasta da versão, grava o ponteiro de versão atual de forma atômica, cria o atalho no menu Iniciar e inicia o lançador.
3. No primeiro uso, cria a pasta privada do produto, o cofre do sistema ([ADR 0026](0026-operating-system-vault.md)) e as pastas de perfil de conta ([ADR 0022](0022-account-profile-folders-and-automatic-switching.md)). Detecta as ferramentas de IA instaladas só pelo comando de status delas (C1); nunca abre credencial, nunca faz login nem logout.
4. Desinstala removendo só as pastas do produto e o atalho do menu Iniciar criado por ele, por caminho literal conferido; nunca toca nas pastas das ferramentas de IA nem nos arquivos do usuário.
5. Organização de arquivos: o dono escolhe uma pasta; o produto faz o backup, gera um plano (dry-run) listando cada movimento, pede autorização item a item pelo portão de ações destrutivas e confere de novo depois de executar (R6). Nada fora da pasta escolhida; nada apagado, só movido.

**Fica para depois:** macOS e Linux, assinatura de código do instalador, relé e PWA remotos, atualização automática iniciada pelo instalador, instalação para todos os usuários, cobertura de outras ferramentas além das já adaptadas.

**Como se testa:** (a) um job do CI em runner Windows limpo executa instalar, iniciar, consultar a saúde do daemon, atualizar e desinstalar, e falha se sobrar arquivo do produto ou se algo fora das pastas do produto mudar; (b) um roteiro de Windows Sandbox (`.wsb`) no repositório permite repetir o mesmo caminho num PC descartável, sem depender da máquina do mantenedor.

**Parâmetros (P8):** origem do pacote, pasta de instalação, atalhos e organização de arquivos ligada ou não ficam em `defaults/installer.toml`, com padrão e explicação.

**Fatias, uma issue cada, com teste:** pacote e manifesto assinado no CI; programa de instalação por usuário; desinstalação segura; primeiro uso (pastas, cofre, detecção por status); organização de arquivos com plano, backup e autorização por item; teste no runner limpo e roteiro de Sandbox.

## Consequências
- Sem certificado de código, o Windows pode avisar sobre o instalador; o manifesto assinado protege o conteúdo, não o aviso. Plano B: documentar o aviso até haver certificado.
- Pior caso: instalação interrompida. A versão anterior e o ponteiro atômico permitem voltar; a desinstalação só remove o que o produto criou.
- Medição: taxa de sucesso do job de instalação limpa e tempo até o primeiro daemon saudável.
- Condição de reversão: se o instalador por usuário não conseguir iniciar o lançador sem administrador, revisar este ADR para um instalador de máquina com elevação explícita.
