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

**Partida num PC limpo** (especificação; nada disto existe ainda além do que a coluna "Hoje" indica):

1. *Artefatos de uma versão* (ativos da publicação, todos obrigatórios): `ads-<versão>.zip` (lançador, daemon, host de terminal e casca na raiz), `ads-<versão>.update.json` (manifesto `urn:ads:record:update-manifest:1`, SHA-256 por arquivo), `ads-<versão>.update.json.sig` (assinatura Ed25519 dos bytes exatos do manifesto, base64 numa linha). Hoje: o CI gera o zip e o manifesto, e o workflow manual `release-draft.yml` assina o manifesto e cria a release como rascunho; publicar é do mantenedor. A chave pública `update-signing.pub` não é ativo da publicação nem entra no zip: o zip só pode conter o que o manifesto lista, e uma chave dentro do pacote seria confirmada por ela mesma.
2. *Chave pública confiável.* Quem assina é a chave do mantenedor (ADR 0015). A chave (32 bytes em base64) e seu SHA-256 ficam no repositório, em `docs/`, na `develop`, canal diferente dos ativos da publicação; quem baixa compara o SHA-256 que o instalador imprime com o do repositório e com o da página do projeto. Quem controla só os ativos da publicação não troca a chave. A chave nunca é lida da pasta do pacote: o passo de partida a entrega por `--public-key`, pois o padrão `update-signing.pub` parte da pasta do lançador, que no primeiro uso é a do pacote. Depois da primeira instalação, a chave confiável é a já instalada; trocá-la exige uma nova versão da chave publicada pelo mesmo canal, nunca um arquivo dentro de uma atualização. Hoje: não existe chave publicada nem comparação de SHA-256 no lançador (fatia futura).
3. *Preparo no PC.* O dono (ou o script de partida, fatia futura, que só baixa e prepara) baixa os três ativos para uma pasta nova e vazia, extrai o zip numa irmã `ads-<versão>` (assim o manifesto padrão `ads-<versão>.update.json` fica ao lado da pasta) e não executa nada de dentro dela antes da conferência. O lançador não baixa nada; só o passo de partida usa a rede. Limite honesto: quem roda a conferência, `ads-launcher.exe`, vem do mesmo download que confere. Por isso o passo de partida compara o SHA-256 do `ads-launcher.exe` extraído com o valor publicado no repositório (segundo canal) antes de executá-lo, e a falta dessa comparação deixa o risco de um pacote adulterado inteiro, lançador incluído, quando um atacante controla os ativos e o dono não compara a chave.
4. *Verificação antes de qualquer mudança instalada.* Ordem fixa, e a primeira falha encerra sem gravar nada: (a) chave legível e com SHA-256 igual ao confiável; (b) assinatura Ed25519 estrita sobre os bytes do manifesto; (c) pasta extraída contra o manifesto (SHA-256, sem arquivo faltando ou sobrando, sem caminho inseguro, link ou ponto de reanálise, dentro dos tetos); (d) raiz do produto válida. Só então vêm pastas, cópia, conferência da cópia e, por último, o ponteiro atômico. Hoje: (b) a (d) existem em `--installer-plan --package` e `--installer-apply --consent --package`; (a) não.
5. *Consentimento.* Primeiro a simulação `--installer-plan --package ... --public-key ...`, que não grava nada e lista cada passo (pastas, cópia da versão, atalho); sem erro na verificação, a pessoa confirma e então roda `--installer-apply --consent`, que sem `--consent` recusa. Sem administrador, sem elevação, sem alterar `PATH` nem registro, sem executar login ou logout de ferramenta de IA (C1). O aviso do Windows sobre instalador sem certificado é documentado no mesmo lugar da chave, com o passo a passo para o dono continuar de propósito.
6. *Relato de erro.* Recusa de pacote: mensagem `package blocked, nothing was changed: <motivo>` e código diferente de zero; o motivo nunca cita o conteúdo da chave nem da assinatura. Falha depois da verificação: o passo e o motivo vão para o diário só-anexo `installer-apply.jsonl` (pode conter caminhos locais) e o comando para; rodar de novo retoma. O relato fica no PC: o produto não envia nada sozinho (telemetria só com aceite explícito, P7); quem pede ajuda copia o diário depois de ler o que ele contém. Nunca entram no relato conteúdo de credencial, variável de ambiente nem saída bruta de ferramenta.
7. *Parâmetros (P8).* Origem e canal do pacote, SHA-256 confiável da chave e do lançador, endereço do repositório de referência e se o passo de partida baixa ou só confere vão para `defaults/installer.toml`, cada um com padrão e explicação; o endereço só é definido com a publicação.

**Fora desta decisão:** implementar o passo de partida, assinar no CI e publicar a versão; cada um é uma fatia com issue própria.

**Fica para depois:** macOS e Linux, assinatura de código do instalador, relé e PWA remotos, atualização automática iniciada pelo instalador, instalação para todos os usuários, cobertura de outras ferramentas além das já adaptadas.

**Como se testa:** (a) um job do CI em runner Windows limpo executa instalar, iniciar, consultar a saúde do daemon, atualizar e desinstalar, e falha se sobrar arquivo do produto ou se algo fora das pastas do produto mudar; (b) um roteiro de Windows Sandbox (`.wsb`) no repositório permite repetir o mesmo caminho num PC descartável, sem depender da máquina do mantenedor.

**Parâmetros (P8):** origem do pacote, pasta de instalação, atalhos e organização de arquivos ligada ou não ficam em `defaults/installer.toml`, com padrão e explicação.

**Fatias, uma issue cada, com teste:** pacote e manifesto assinado no CI; programa de instalação por usuário; desinstalação segura; primeiro uso (pastas, cofre, detecção por status); organização de arquivos com plano, backup e autorização por item; teste no runner limpo e roteiro de Sandbox.

## Consequências
- Sem certificado de código, o Windows pode avisar sobre o instalador; o manifesto assinado protege o conteúdo, não o aviso. Plano B: documentar o aviso até haver certificado.
- Pior caso: instalação interrompida. A versão anterior e o ponteiro atômico permitem voltar; a desinstalação só remove o que o produto criou.
- Medição: taxa de sucesso do job de instalação limpa e tempo até o primeiro daemon saudável.
- Condição de reversão: se o instalador por usuário não conseguir iniciar o lançador sem administrador, revisar este ADR para um instalador de máquina com elevação explícita.
