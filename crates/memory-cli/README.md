# ads-memory-cli

Linha de comando da memória: o binário `ads-memory`, sobre a biblioteca [`ads-memory`](../memory/README.md).

Estado: `main` distribui todos os comandos; `hook`, `hooks print`, `search`, `export`, `delete`, `prune`, `health`, `recovery-code`, `backup` e `restore` têm comportamento.

| Comando | Trabalho | Hoje |
|---|---|---|
| `hook` | Recebe um evento da ferramenta (`--tool claude` ou `codex`). | Implementado e testado; o cofre só existe no Windows, e nos outros sistemas o evento aceito é contado e descartado. |
| `spool` | Leva ao banco os eventos que o `hook` deixou em espera. | Avisa e sai com 2. |
| `hooks print` | Mostra a configuração dos ganchos para o dono colar (`--tool claude` ou `codex`); nunca a instala. `hooks-print` é um apelido, com a mesma saída. | Implementado e testado ([abaixo](#configuração-dos-ganchos)); o instalador ainda não põe o programa no caminho impresso. |
| `search`, `export`, `delete`, `prune`, `health`, `recovery-code`, `backup`, `restore` | Comandos do dono, um módulo cada em `src/commands`. | Implementados e testados ([abaixo](#comandos-do-dono)); sem cofre, saem com 3. |
| `import` | Comando do dono, no mesmo lugar. | Avisa e sai com 2. |

O `hook` lê até 8 MiB, decide pela [política](../../docs/memory-layers.md#decisão-de-captura), troca segredos, corta, decide de novo sobre o texto que ficou e só então cria a chave ou grava. Tudo fica na pasta privada do usuário (`%LOCALAPPDATA%\ads` no Windows):

- `memory-layers.toml`: valores do usuário sobre os padrões, opcional; só as chaves que mudam.
- `memory-spool/`: eventos cifrados que acharam o banco ocupado; cada `hook` seguinte que grava um evento consulta de novo a política e guarda até 8; o que ignora ou descarta o seu não mexe na fila. Cada arquivo, mesmo vazio, conta em blocos de 4 KiB para `capture.spool_max_mib`. Um arquivo maior que o maior evento possível (8 MiB da entrada mais o envelope da cifra) não é lido inteiro: sai da fila e é contado como ilegível. Processos ao mesmo tempo podem passar desse teto em um evento cada. Só o arquivo com o nome que o `hook` dá a um evento (32 dígitos hexadecimais, com a terminação do temporário enquanto é escrito) é da fila: qualquer outro ocupa espaço no teto, mas não é contado como evento nem removido.
- `memory-drops`: contador de eventos perdidos por motivo, sem conteúdo.

A chave é criada no cofre no primeiro evento, ou pelo `recovery-code`, só enquanto não existe nenhum banco nem evento em espera. A mesma conferência, sob a mesma trava, vale para a chave que o `restore` põe no cofre: ela só entra se abre tudo o que espera em `memory-spool/`. Sem cofre, o evento é descartado.

`store.path` não pode apontar para a pasta privada nem para dentro dela, a não ser para o próprio `memory.db`, e tem de terminar no nome do arquivo. O nome não pode terminar em `-journal`, `-wal` ou `-shm`. Com outro valor, os comandos do dono saem com 3 e dizem que o campo é esse, e o `hook` descarta o evento e o conta como falha do banco. O mesmo acontece quando o arquivo é uma cópia de segurança, com qualquer nome: ela fica como estava, e a resposta indica o `restore`. Essa resposta só vem com a chave da memória no cofre: sem ela, os comandos param antes de olhar o arquivo e dizem que o cofre não tem a chave, e o `hook` conta o evento como cofre indisponível.

Com `backup.recovery_code = "required"` (padrão), o `hook` só grava depois de um código de recuperação confirmado ([abaixo](#código-de-recuperação)). Até lá não grava evento, não cria banco nem chave, não deixa nada em espera e sai em silêncio, como com o gravador desligado. Se já existe um banco sem código, o evento que a política recusaria continua contado em `memory-drops`. Se o banco nem abre para dizer se tem o código, o evento é descartado e contado como banco ocupado.

`hook` sai com 0 em silêncio até quando o código dele entra em pânico, para nunca atrapalhar a sessão da ferramenta. Há um só aviso, de uma linha na saída de erro e também com 0: a pasta privada existe, mas foi recusada (outra conta a alcança, por exemplo), e por isso nada é gravado nem contado. Comando ausente ou desconhecido mostra o uso na saída de erro, sem repetir o que foi digitado, e sai com 2.

### Latência do `hook`

Windows 11, i7-12650H, 26/12/2026, compilação `--release`, 200 inícios com 50 000 eventos já gravados, em duas execuções:

| Processo | p50 | p95 |
|---|---|---|
| `hook` | 58 e 63 ms | 281 e 166 ms |
| vazio | 19 e 21 ms | 121 e 122 ms |

O p95 varia bastante entre execuções numa máquina em uso. O processo medido é o do teste, que chama o mesmo código do `hook` com uma entrada de teste do cofre. Para repetir: `cargo test --release -p ads-memory-cli --test hook_latency`; o CI falha se o p95 passar de 1000 ms (`ADS_HOOK_LATENCY_P95_MS`).

## Configuração dos ganchos

`ads-memory hooks print --tool codex` escreve na saída padrão um JSON com um grupo por evento nativo da ferramenta:

```json
{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "command": "C:\\Data\\ai-develop-setup\\ads-memory.exe hook --tool codex",
            "type": "command"
          }
        ]
      }
    ]
  }
}
```

- **Onde colar.** No `settings.json` da ferramenta Claude ou no `hooks.json` da Codex, na pasta de configuração dela. Se o arquivo já tem `hooks`, junte os eventos aos que existem. O comando não abre, não lê nem altera nenhum arquivo da ferramenta.
- **Eventos.** Os de `capture.events` da [política](../../docs/memory-layers.md), com os valores do usuário; os nomes nativos vêm do adaptador de cada ferramenta. Quem muda `capture.events` imprime e cola de novo. O tipo que a ferramenta não tem (`failure` na Codex) fica de fora; se não sobra nenhum, o comando diz isso e sai com 1.
- **Programa.** Sempre `ads-memory` na [raiz do produto](../launcher/README.md#layout-de-instalação-por-usuário-e-desinstalação) (`%LOCALAPPDATA%\ai-develop-setup\ads-memory.exe` no Windows), nunca em `versions/<versão>`, que muda a cada atualização. O pacote ainda não traz esse programa: enquanto ele não está lá, um aviso sai na saída de erro.
- **Conferência.** Antes de imprimir, o comando aplica as regras do instalador. A pasta de dados tem de ser absoluta e normalizada, e não a raiz de um volume; a pasta do produto não pode ser nem conter uma pasta protegida, como o perfil. A pasta do produto e o programa, quando existem, têm de ser só do usuário e não podem ser links. No Unix, o programa precisa da permissão de execução, e as pastas acima da pasta do produto têm de ser do root ou do usuário e só o dono pode gravar nelas, também antes de o programa ser instalado; valem também o grupo privado do usuário (o de mesmo número, se no Linux a pasta não tem lista de acesso estendida) e a pasta com o sticky bit, desde que o que vem abaixo dela já exista. Um link no caminho é conferido onde está e no destino, que tem de existir. No Windows as pastas acima não são conferidas; as duas formas de escrever um volume (`C:\` e `\\?\C:\`) contam como a mesma. O que não passa é recusado para as duas ferramentas.
- **Caminho com espaço.** A Claude recebe programa e argumentos separados, sem shell. A Codex recebe uma linha de shell: no Windows, só as partes com espaço ficam entre aspas (`C:\"My Data"\ads-memory.exe`), porque essa forma vale no `cmd` e no PowerShell; o Git Bash não a aceita. No Windows, `/` na pasta de dados vale como separador e sai como `\`; um volume na forma `\\?\` sai na forma comum (`C:\` ou `\\server\share`) e, se não tem uma, é recusado para a Codex; um caminho com `%`, `!`, `$`, crase ou aspas duplas é recusado para a Codex. Um caminho com `${` é recusado para as duas ferramentas, em qualquer sistema, porque a Claude troca os marcadores dela (`${CLAUDE_PROJECT_DIR}`, por exemplo) mesmo sem shell.
- **Saídas.** 0, impresso; 1, nenhum evento a imprimir; 2, ferramenta desconhecida, valor ausente ou argumento a mais, sem repetir o que foi digitado; 3, política, pasta, programa ou caminho que não dá para usar.

Formato da Codex lido no [código da ferramenta](https://github.com/openai/codex/blob/f8cc658d4616a071489aa0d2d67a04b57cb20412/codex-rs/protocol/src/hooks.rs), no commit que o [adaptador](../adapters/codex/README.md#captura-de-eventos) usa; o da Claude, na [referência de ganchos](https://code.claude.com/docs/en/hooks), lida em 26/12/2026. Colar numa sessão real das ferramentas ainda não foi exercitado.

## Comandos do dono

Funcionam com o daemon parado e com o gravador desligado, e leem a mesma política do `hook`. Os exemplos vêm de um armazenamento sintético.

```
$ ads-memory search login --limit 1
2026-01-15T08:00:00.101Z  claude  session-1  C:/dev/app
    fix the login test

Stopped at the result limit: events before 2026-01-15T08:00:00.101Z were not examined.
To continue, repeat the search with --after +7b+22time_ms+22:1768464000101+2c...

$ ads-memory export --to D:\exports\app.jsonl --folder C:/dev/app
2 events written, 0 left out because of the isolated folders.
The file is not encrypted: whoever reads it reads the prompts, commands and folders.

$ ads-memory delete --session session-1
2 events would be deleted. Nothing was deleted yet.
To delete exactly these, repeat the command with --confirm df20f261f51e3bbb
Older backup copies still have these events until they rotate out.
```

- `search` para em `search.time_limit_ms` ou `search.limit`; `--time-limit-ms` (até 60000) e `--limit` valem por uma chamada. Uma busca inteira em 400 mil eventos leva de 11 a 15 s, mais que o padrão de 3 s.
- `export` só grava arquivo novo, em caminho absoluto, numa pasta que existe e é só do usuário. Recusa a pasta privada da memória e as que estão dentro dela, como a fila de espera.
- `delete` recebe `--session`, `--folder` (sem as subpastas) ou `--from` com `--until`. Antes de contar, guarda os eventos em espera; se algum não entra, recusa. Quando a causa é uma entrada que nunca vai abrir (com o nome de um evento, uma subpasta ou um arquivo que outra conta alcança), a recusa mostra o caminho da pasta de espera, para o dono corrigir; nada ali é removido. Os que a política de agora não aceita, ou que não abrem, são descartados, e toda resposta depois disso diz quantos (`waiting_dropped`). Com o gravador desligado, ou à espera de um código de recuperação, nenhum evento em espera é guardado nem descartado: a contagem funciona, e `--confirm` é recusado enquanto houver algum, porque ele poderia voltar; ligue o gravador, ou crie o código, e repita. Se o que resta ali é uma entrada que nunca vai abrir, essa recusa também mostra o caminho da pasta. Um código antigo não apaga nada.
- Os três dizem quantos eventos esperavam quando contaram e por isso podem não ter entrado na resposta (`waiting`; `null` se não der para contar). Sem banco e sem essa contagem, nenhum cria um.
- `health` diz também quando nada é gravado por falta do código de recuperação, e qual comando o cria (`needs_recovery_code`); a saída não muda por isso.
- Com uma `backup.directory` que não é absoluta neste sistema, que não é uma pasta ou que outra conta alcança, `health` não conta cópias, diz o motivo (`backup_directory_refused`; `backups` fica `null`) e faz as outras conferências; a saída não muda por isso. Uma cópia que não dá para ler agora sai com 3; uma que o `restore` recusaria não é contada.
- `--from` inclui a data e `--until` não; valem `2026-01-15` (meia-noite UTC) e RFC 3339, com até 9 dígitos na fração do segundo. Os eventos têm milissegundos inteiros: um limite entre dois deles vale a partir do seguinte.
- `--json` troca o texto por um objeto numa linha, com `version` (hoje 1) e `command`. Erros continuam em texto, na saída de erro, menos no `delete` depois de tratar os eventos em espera: a recusa também é um objeto na saída padrão, com `error`.
- Saídas: 0, feito, mesmo sem resultado; 1, recusado (código que não confere, destino não aceito, evento ainda em espera); 2, argumento errado; 3, nada gravado ainda, ou armazenamento, cofre ou política que não dá para usar.

### Código de recuperação

`ads-memory recovery-code` cria um código, mostra-o uma vez e pede que seja digitado de volta; só então ele vale.

- Só funciona num terminal: com a entrada ou a saída redirecionada, recusa e não cria nada. Não recebe o código como argumento nem tem `--json`.
- Texto errado não altera nada e pode ser digitado de novo; uma linha com mais de 256 bytes, sem contar o fim de linha, conta como texto errado. Enter sem texto, ou o fim da entrada, sai com 1 e mantém o código que valia.
- Se já existe um código confirmado, avisa antes de mostrar o novo que ele será substituído. As cópias antigas continuam abrindo só com o código da época.
- Com o gravador ligado, cria o banco e a chave quando ainda não existem; eles ficam mesmo que o código não seja confirmado. Com o gravador desligado, só funciona sobre um banco que já existe.
- O código e o que foi digitado são apagados da memória do processo depois do uso. O que o terminal mostrou continua na tela e no histórico dele.

### Cópia de segurança

`ads-memory backup` grava uma cópia do armazenamento em `backup.directory`, reabre-a, lê todos os eventos dela e só depois remove as que passam de `retention.backups_kept`.

```
$ ads-memory backup
Backup copy: D:\copies\memory-backup-20260115T080000000Z.db
2 events in it, 0 older copies removed by the rotation.
```

- Nunca cria banco nem chave, e funciona com o gravador desligado. A pasta das cópias é criada se só ela falta; a pasta acima tem de existir.
- Um evento que não abre faz a cópia ser recusada como danificada, com 3; as cópias antigas ficam. Uma cópia antiga que o `restore` recusaria não ocupa lugar na rotação nem é removida.
- Sem `backup.directory`, com ela na pasta privada da memória, dentro do perfil do usuário (`USERPROFILE` no Windows, `HOME` nos outros), ou sem o código que `backup.recovery_code = "required"` exige, não grava nada, diz o que configurar ou qual comando rodar e sai com 1. Sem banco, sem a variável do perfil ou com um perfil que não dá para comparar, sai com 3.
- `backup.directory` relativa ou de dispositivo (`\\.\`, `\??\`, `\\?\UNC\`) faz a política inteira ser recusada, com o gravador ligado ou desligado: os comandos do dono saem com 3 e dizem que o campo é esse. Vazia, só com o gravador ligado; com ele desligado, só o `backup` recusa, com 1. O prefixo `\\?\` antes de uma unidade é aceito, e a pasta é comparada como a mesma sem ele.
- Uma segunda cópia para a mesma pasta, enquanto a primeira roda, espera cerca de 200 ms, diz `memory: Busy`, sai com 3 e não grava cópia. A trava é o arquivo `memory-backup.lock` dessa pasta, que fica lá. Basta repetir depois.
- Os eventos em espera não entram na cópia; a resposta diz quantos eram (`waiting`).
- Uma rotação que não terminou e cada arquivo que uma remoção deixou com outro nome (`.ads-remove-*`) aparecem na resposta, que continua com 0 porque a cópia nova está boa. Quando a cópia falha e deixa um arquivo, o erro traz o nome. Nada remove esses arquivos depois, nem o `.tmp` de uma cópia interrompida: cabe ao dono.
- `--json` traz `path`, `events`, `removed`, `rotated`, `left` e `waiting`. Os erros não mostram caminho, código nem chave.

### Restauração

`ads-memory restore <cópia>` põe uma cópia de volta num arquivo novo: o lugar do armazenamento na política ou, com `--to`, outro caminho absoluto. A biblioteca confere a cópia e a chave antes de gravar, e lê todos os eventos antes de dar o nome final ao arquivo.

```
$ ads-memory restore D:\copies\memory-backup-20260115T080000000Z.db
Type the recovery code of the copy, or only Enter to leave:
Restored store: C:\data\ads\memory.db
2 events in it. The memory key was put into the vault.
Events that were deleted after the copy was made are there again.
```

- Com a chave no cofre, não pede código. Sem ela, ou com `--code`, pede o código que valia quando a cópia foi feita, com o mesmo limite de linha do `recovery-code`; um texto que não é um código pode ser digitado de novo, e Enter sem texto sai com 1. O código só é lido num terminal: com a entrada ou a saída de erro redirecionada, recusa e sai com 1. A pergunta vai para a saída de erro. O código nunca é argumento e não aparece em resposta nem em erro.
- Funciona com o gravador desligado e num computador novo: cria a pasta privada, se só ela falta, e põe no cofre vazio a chave da cópia. Nunca cria uma chave nova nem troca a que existe.
- Se há eventos em `memory-spool/` que a chave da cópia não abre, ela não entra no cofre vazio e nada é gravado (sai com 1): restaure uma cópia do armazenamento a que eles pertencem ou, para desistir deles, tire do lugar o que há nessa pasta.
- `--to` não aceita a pasta privada nem as que estão dentro dela, a não ser o próprio `memory.db`, e tem de terminar no nome do arquivo. Também não aceita os nomes que `store.path` recusa.
- Enquanto um `hook` ou outro comando usa a chave, espera cerca de 200 ms, diz `memory: Busy` e sai com 3. Basta repetir depois.
- Um arquivo que já existe fica como estava: tire-o do lugar, com os `-wal`, `-shm` e `-journal` dele, ou use `--to`. Um armazenamento restaurado com `--to` só é usado pelos outros comandos quando `store.path` da política o aponta.
- Sai com 1 quando recusa: arquivo que já existe, código que não abre a cópia ou é de outro armazenamento, cópia sem código, pasta que outra conta alcança, pasta reservada. Sai com 3 com outra chave no cofre, cópia de um armazenamento cuja chave tem outro nome, cópia que não dá para abrir, ou cofre ou política que não dá para usar. Uma cópia danificada e um arquivo que não é cópia têm o mesmo erro, que cita os dois casos, e também saem com 3.
- Depois de um erro não há arquivo novo nem chave nova; quando um deles não pôde ser removido, a resposta diz isso e o que fazer. A exceção, em que a chave fica no cofre, está no [README da biblioteca](../memory/README.md#cópia-e-restauração). Um arquivo que uma remoção deixou com outro nome (`.ads-remove-*`) aparece no erro. O `.tmp` de uma restauração interrompida fica na pasta do destino: cabe ao dono apagá-lo.
- Depois que o banco tem o nome final, nada o remove, nem a chave dele. Se a gravação da pasta no disco respondeu com um erro, ou o arquivo temporário não pôde ser removido, a resposta diz isso e continua com 0, porque o banco já pode ser usado: guarde a cópia e confira o banco depois de reiniciar o computador.
- O caminho da resposta é o da pasta em que o banco está, mesmo que um link do caminho pedido tenha mudado durante a restauração.
- `--json` traz `path`, `events`, `key_stored`, `flush_failed` (`true` se a gravação da pasta no disco respondeu com um erro; `false` só diz que nenhuma falha foi informada, não que o arquivo está no disco), `left` (o temporário que ficou; vazio se outro arquivo já tem esse nome), `deleted_after_copy_restored` (sempre `true`: os eventos apagados depois da cópia voltam) e `waiting`, os eventos que esperavam antes de a cópia ser lida.
