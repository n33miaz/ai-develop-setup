# Teste de instalação em um PC limpo

Use uma sessão nova do Windows Sandbox para cada ensaio. Hoje é possível conferir a configuração do Sandbox e, com os binários desktop da mesma compilação, medir a prontidão do daemon. O [workflow de pacote](../.github/workflows/package.yml) publica um ZIP com arquivos de teste e um manifesto de hashes. O [job de PC limpo](../.github/workflows/clean-pc.yml) testa o verificador de arquivos e roda a instalação e a desinstalação do lançador num perfil falso, sem pacote, e o [ensaio de instalação e atualização](#ensaio-de-instalação-e-atualização-no-runner) com pacotes sintéticos. A ordem dos comandos de instalação, resumo, atualização, rollback e desinstalação está em [Sequência de comandos](installer.md#sequência-de-comandos); as etapas que exercitam o pacote real ficam pendentes.

## Pré-requisitos

| Etapa | O que conferir antes de começar |
|---|---|
| Ambiente | Host Windows 10/11 x64 com o Windows Sandbox habilitado. Tenha Python no host para o teste da configuração. Registre a versão e a compilação do Windows. |
| Instalação — bloqueada | Exige instalador por usuário que funcione offline, pacote e manifesto da mesma versão, assinatura do manifesto, chave pública obtida por canal confiável e instruções de verificação. O pacote instalável, o manifesto assinado e o programa de instalação estão pendentes. |
| Saúde — disponível com binários desktop | Com os padrões do lançador, confira a presença de `ads-launcher.exe`, `ads-ptyhost.exe`, `ads-daemon.exe` e `ads-shell.exe` da mesma compilação. Registre a versão ou commit de origem. |
| Desinstalação — bloqueada | Exige instalação concluída, desinstalador oficial e relação das pastas e atalhos que a versão deve remover. A implementação está pendente. |

O [estado do instalador](installer.md) acompanha essas dependências. A conferência da chave pública, dos SHA-256 e o aviso do Windows estão em [Verificação de uma publicação](release-verification.md). Se faltar uma entrada, marque a etapa como **bloqueada** e registre qual entrada faltou.

## Abrir o ambiente

1. Na raiz do repositório, no host, execute `python -B tools/test_sandbox_config.py -v`. Espere `OK`. O teste lê o XML e exige rede desabilitada e todas as pastas mapeadas somente para leitura.
2. No host, prepare a pasta de entrada indicada em [clean-pc-install.wsb](../tools/sandbox/clean-pc-install.wsb). O caminho é `C:\clean-pc-test\input` tanto no host quanto no convidado. Inclua somente as entradas da etapa escolhida. O convidado poderá ler tudo ali.
3. Abra esse arquivo `.wsb` no host. No convidado, confira os nomes com `Get-ChildItem -LiteralPath 'C:\clean-pc-test\input' -Name` e mantenha a rede desligada. Confirme que o PowerShell do convidado roda sem elevação com o comando abaixo. Prossiga se o resultado for `False`. Se só houver sessão elevada, registre a falta de sessão comum como bloqueio.

   ```powershell
   $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
   $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
   ```

4. Para o ciclo completo, anote antes da instalação se existem as pastas e os atalhos previstos pela versão. Eles devem estar ausentes. Crie arquivos de teste com conteúdo sintético fora das pastas do produto, em pastas graváveis do perfil do convidado: ao menos um arquivo em pasta do usuário e arquivos em pastas sintéticas de ferramentas externas (sem usar dados ou credenciais reais). Anote a existência e o SHA-256 de cada arquivo com `Get-FileHash -LiteralPath <arquivo> -Algorithm SHA256`, substituindo `<arquivo>` pelo caminho entre aspas, e guarde essa referência para o teste de remoção.

## Instalar

Quando as entradas estiverem disponíveis:

1. Use o verificador indicado pela versão com a chave confiável para validar a assinatura do manifesto. Depois confira o SHA-256 de cada arquivo do pacote contra esse manifesto. Registre o identificador da versão e o resultado de cada conferência. Se alguma falhar, marque **falhou** e interrompa antes de executar o instalador.
2. Execute o comando de instalação publicado para a versão com as opções padrão. Confira o resultado indicado pelo instalador, a pasta de versão dentro da raiz por usuário e o executável apontado pelo atalho do menu Iniciar. Os [padrões do instalador](../defaults/installer.toml) preveem esse atalho e deixam o da área de trabalho desligado.
3. Confirme que o instalador iniciou o aplicativo como usuário comum. Se ele já estiver aberto, use o procedimento de parada da seção seguinte antes de testar a abertura pelo atalho. Registre o resultado das duas partidas, o caminho relativo da instalação e os atalhos observados. Um pedido de elevação ou de download impede a aprovação do ensaio offline por usuário.

## Iniciar e consultar a saúde do daemon

Use os binários instalados. Para testar **somente a saúde**, copie o conjunto desktop de origem conhecida para uma pasta gravável do convidado e registre a medição como avulsa. O lançador precisa criar sua pasta privada de controle.

Antes da medição, libere a instalação. Se o aplicativo já estiver aberto, feche as sessões de terminal e solicite a parada do lançador criando o arquivo vazio `stop` na pasta de controle (por padrão, `launcher-control` ao lado do lançador). Aguarde a saída do lançador, da casca e do daemon. A parada normal deixa o host de terminal ativo. Confira o processo da instalação de teste e encerre esse host antes de reutilizar o canal. Consulte o [ciclo de vida do lançador](../crates/launcher/README.md).

No PowerShell do convidado, entre na pasta dos binários e execute:

```powershell
$timer = [Diagnostics.Stopwatch]::StartNew()
.\ads-launcher.exe --check-ready 60
$code = $LASTEXITCODE
$timer.Stop()
[pscustomobject]@{ ExitCode = $code; ElapsedMs = $timer.ElapsedMilliseconds }
```

O comando inicia o lançador em modo desktop (`shell_autostart = true`). Para reproduzir uma instalação com configuração própria, acrescente `--config <arquivo.toml>` após o prazo.

O argumento é o prazo total de prontidão em segundos inteiros positivos. O smoke usa 60 s, incluindo a espera pelo host, pelo daemon e pelo pipe de inicialização. A casca roda sem janela, confere a prova do daemon, autentica com `auth.hello` e espera um `Pong` em resposta ao `Ping` vazio na mesma conexão WebSocket de loopback. A troca de rede não tem limite próprio: vale o prazo total.

| Código | Resultado |
|---|---|
| `0` | O daemon aceitou a sessão autenticada e respondeu dentro do prazo. |
| `1` | A prontidão não foi confirmada. Inclui falha de partida, instalação em uso, recusa de autenticação, queda da conexão e prazo esgotado. |

Ao sair, o lançador encerra os processos que iniciou para a consulta.

Um runner que já iniciou `ads-daemon --desktop` e controla o pipe de inicialização também pode ligá-lo diretamente à entrada de `ads-shell --check-ready` e aguardar o mesmo código de saída. Nesse caso, o runner aplica seu prazo desde a partida, inclusive à espera de dados no pipe. Conecte os descritores diretamente entre os processos para manter o token fora dos argumentos, de arquivos e do console.

## Conferir o PowerShell

Antes de testar ferramentas que dependem do PowerShell 7, confira a prontidão dele com o lançador. A conferência só lê o `PATH` e o sistema de arquivos: não instala nada nem altera o `PATH`.

```powershell
python -B tools/clean_pc_check.py powershell-check --launcher .\ads-launcher.exe
```

| Status do lançador | Resultado |
|---|---|
| `ready` | Passa. |
| `not_found` | Passa. Não há PowerShell 7; nada a corrigir para o ensaio. |
| `store_alias_only` | Falha (código `1`). Só o alias da Microsoft Store está no `PATH`; siga [Codex no Windows](tools.md#codex-no-windows-powershell-da-store-falha-no-sandbox). |

Saída que não seja um JSON com um desses status também falha, com mensagem própria.

## Desinstalar e conferir

1. Após a instalação, com os processos do produto parados, execute no convidado o comando oficial de desinstalação da mesma versão, sem elevação. Registre o resultado informado pelo desinstalador.
2. Confira cada pasta exclusiva e atalho criado na instalação com `Test-Path -LiteralPath <caminho>`, usando o caminho entre aspas. Espere `False` para cada item previsto para remoção. Anote eventuais remanescentes por caminho relativo e preserve-os até concluir a conferência.
3. Repita a conferência de existência e SHA-256 para todos os arquivos sintéticos criados antes da instalação (pasta do usuário e pastas sintéticas de ferramentas externas). Todos devem continuar presentes com o mesmo SHA-256. No runner, o [verificador de arquivos](../tools/clean_pc_check.py) também compara o perfil sintético antes e depois da instalação e remoção, detectando mudanças fora da pasta do produto.
4. Registre o resultado antes de fechar o Sandbox. O descarte do convidado encerra o ensaio.

## Ensaio de instalação e atualização no runner

O job `clean-pc` compila o lançador e roda `tools/update_rehearsal.py --launcher <ads-launcher.exe>`, sem rede e sem binários reais do produto. O script monta, numa pasta temporária, um perfil falso (`Local`, `Roaming`, `User`, com arquivos sintéticos) e três pacotes sintéticos feitos pelo `tools/package/build_package.py` com `--commit` e `--created-at`, assina o manifesto de cada um com uma chave de teste descartável (pelo mesmo `build_package.py`, sem dependências) e usa só `--installer-apply --consent --package --public-key`:

1. Instala a primeira versão e confere a pasta da versão, os bytes de cada arquivo e o ponteiro `current`.
2. Atualiza para a segunda versão (com um arquivo a mais e outro a menos) e confere que o ponteiro mudou, que a versão anterior continua intacta e que repetir a atualização não muda nada.
3. Tenta instalar um terceiro pacote com um arquivo alterado depois do manifesto e exige recusa, sem mudar a versão atual e sem publicar pasta de versão.
4. Compara, com o [verificador de arquivos](../tools/clean_pc_check.py), o perfil fora da pasta do produto entre a instalação e o fim da atualização, e confere os arquivos sintéticos do usuário.

O código de saída é `0` quando tudo passa e `1` com a divergência em `stderr`. Os testes do script (`tools/test_update_rehearsal.py`) usam um lançador falso que segue o mesmo contrato e quebram uma regra por vez; com `ADS_LAUNCHER_EXE` apontando para o lançador compilado, rodam também contra o binário real. O ensaio não cobre a recusa por assinatura inválida, o desinstalador nem a atualização iniciada pelo próprio produto, que seguem pendentes.

## Resultado

Identifique a compilação do Windows e a versão do pacote ou dos binários. Para cada etapa, marque **passou**, **falhou** ou **bloqueada**, com a evidência correspondente. Use somente caminhos relativos e dados sintéticos.

| Etapa | Evidência a registrar |
|---|---|
| Ambiente | Resultado da suíte, abertura do convidado e presença das entradas esperadas. |
| Instalação | Resultado da assinatura e dos hashes, saída do instalador, pasta de destino e abertura pelo atalho. |
| Saúde | Origem dos binários (instalação ou avulsa), prazo, código de saída e duração em milissegundos. |
| PowerShell | Status informado por `powershell-check` e código de saída. |
| Desinstalação | Resultado do desinstalador, presença ou ausência de cada item esperado e comparação dos arquivos sintéticos (usuário e ferramentas externas) antes e depois. |

O ciclo completo passa quando instalação, saúde dos binários instalados e remoção passam na mesma sessão do Sandbox.
