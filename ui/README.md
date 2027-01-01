# Interface web

## Interface e conexão local

Em `ui/`, execute `npm ci` e `npm run dev`. O Vite escuta em `127.0.0.1:5173`
no desenvolvimento e na prévia, o mesmo endereço do `ui_base_url` padrão do núcleo. Se a porta estiver ocupada, o Vite para em vez
de pular para outra. Sem credenciais, a interface mantém
os exemplos locais. A URL entregue pelo núcleo contém `#core=ws://127.0.0.1:<porta>&token=<token>`;
a interface remove o fragmento, guarda as credenciais apenas no `sessionStorage`
da aba e autentica com `auth.hello` antes de enviar comandos. Recarregar a aba
reutiliza as credenciais; reiniciar o núcleo exige abrir a URL nova.
Armazenamento indisponível não impede a conexão iniciada pelo fragmento.

`VITE_CORE_SESSION_STREAMS` configura os streams de sessões conhecidos, separados
por vírgula, por exemplo `session/session-a,session/session-b`. O padrão recomendado
é vazio: os contratos atuais não oferecem descoberta de sessões nem assinatura
global. Configure os streams no ambiente de `npm run dev` ou `npm run build`;
reinicie o servidor ou reconstrua a interface para trocar a lista. Nenhum token
deve entrar nessa variável. No modo ao vivo, a lista e o terminal são reconstruídos
dos eventos desses streams, sem dados de exemplo.

Para conectar a interface a terminais reais, siga o [guia do daemon](../crates/daemon/README.md).

Conectada, a interface mostra um botão de abertura para cada ferramenta que o
daemon informa em `harness.list`. Enquanto a consulta não volta, um aviso diz que
ela está em andamento. Sem botões, cada caso tem o seu aviso: lista vazia;
falta de resposta em 10 segundos (reabra a URL da execução); daemon anterior ao
comando, que responde `METHOD_NOT_FOUND` (atualize o daemon; reabrir a URL não resolve);
e outra recusa do daemon, com aviso neutro. Os botões ficam desativados quando
nenhum apelido está disponível. A interface mostra os apelidos das pastas de
trabalho indisponíveis na partida, que o daemon informa em `missing_workdir_aliases`:
caminho que não existe, que não é uma pasta ou que não pode ser resolvido, como
uma unidade inacessível. A fila e as aprovações continuam visíveis. Cada
conexão autenticada tem uma geração própria: a lista, o apelido e os botões
valem só para a geração que os recebeu, então uma reconexão volta ao aviso de
consulta em andamento mesmo que a tela não chegue a mostrar a queda. `VITE_CORE_HARNESSES` (identificadores separados
por vírgula, padrão vazio) vale só como reserva no modo de exemplo, sem núcleo,
onde os botões ficam desativados. `VITE_CORE_WORKDIR` escolhe o apelido de pasta,
com padrão `default`; se o daemon não conhecer esse apelido, a interface usa o
primeiro que ele informar, e nunca um que ele não informou. Ao abrir, a interface assina o stream e envia
`session.open`. Recusas aparecem como aviso traduzido. A sessão recebe foco
ao abrir, e a digitação e a colagem enviam `session.write` em blocos ordenados
de até 65.536 bytes.
O tamanho ajustado envia `session.resize`; `VITE_CORE_RESIZE_DEBOUNCE_MS` define a
espera após o último ajuste (padrão recomendado 150 ms, zero desliga a espera).
Essas variáveis são lidas ao iniciar o Vite ou construir a interface; reinicie ou
reconstrua para alterá-las. Sem callback de entrada, o componente continua só leitura.

Todo pedido que só lê (`harness.list`, `queue.get`, `queue.configured`, `approval.list`,
`usage.get` e `inbox.get`) e a autenticação (`auth.hello`) têm um prazo de resposta de 10 segundos. Quem cria o
cliente o muda com a opção `answerTimeoutMs`, em milissegundos; `listTimeoutMs`, o nome anterior,
vale quando ela falta, e não há variável de ambiente para isso. O teto é 2147483647, o limite do
temporizador do navegador: um valor maior vale o teto. Vencido o prazo, a leitura falha com
aviso e pode ser repetida, inclusive com o mesmo pedido, que volta a esperar a resposta; sem novo
envio, a resposta que chega depois é descartada sem derrubar a conexão. Sem
resposta à autenticação, a tentativa de conexão falha. Comandos que mudam algo não têm esse prazo,
porque a resposta pode chegar tarde e valer, nem `events.subscribe`, cuja confirmação espera os
comandos enviados antes dela.

O cliente do relé é só leitura. Com `allowApprovals: true` (padrão `false`), ele também assina e
envia `approval.answer`; qualquer outra escrita continua recusada. A opção não substitui a recusa
no núcleo, e nenhuma tela cria esse cliente ainda.

No cliente do relé, `envelopeTtlMs` define a validade do envelope e a validade proposta ao comando
remoto, em milissegundos (padrão `60000`). O cliente usa o padrão quando o valor não é um inteiro
seguro positivo ou quando a data resultante não cabe no intervalo representável.

O protocolo não cancela assinaturas. Por isso o cliente WebSocket mantém uma só assinatura no
daemon por stream e conexão e reparte os eventos entre os ouvintes locais, como cada terminal
montado. Sair só desliga o ouvinte; a assinatura continua, guardando os eventos recentes para quem
assinar depois, por exemplo ao voltar a uma sessão. Os eventos guardados chegam a esse ouvinte já
dentro de `subscribe`. Um ouvinte que pede eventos que já não estão guardados recebe só o próprio
fim (`SUBSCRIPTION_REPLAY_UNAVAILABLE`), sem afetar os outros ouvintes nem a conexão, mesmo que o daemon ainda tenha esses
eventos. O cliente não pede de novo ao daemon de propósito: sem cancelamento, uma segunda assinatura
no mesmo stream e conexão ficaria viva para sempre e exigiria ligar vários ids de pedido ao mesmo
stream. `VITE_CORE_REPLAY_EVENTS` (padrão 256) limita os eventos guardados por stream e deve
acompanhar `events_per_stream` do daemon: com valor menor, quem chega depois recebe menos histórico
do que o daemon teria. `VITE_CORE_REPLAY_BYTES` (padrão 4194304) limita o tamanho guardado por
stream, contado em unidades UTF-16 das mensagens recebidas (igual a bytes para texto ASCII). Os dois
valem de 1 em diante; 0, negativos e valores inválidos voltam ao padrão, porque sem nada guardado um
terminal remontado ficaria vazio e uma nova assinatura depois de reconectar daria por encerrada uma
sessão viva.

O contrato atual não traz um marcador de fim do replay nem seu último `seq`.
Na API local, os eventos chegam em ordem de sequência; a fonte classifica como
histórico cada bloco cujo `ts` é anterior ou igual ao instante local da assinatura.
Isso pressupõe o mesmo relógio do daemon local; a igualdade é conservadora para a
resolução de milissegundos. Cada bloco é analisado pelo xterm até seu callback de
conclusão antes do próximo. Durante a análise de um bloco histórico, a entrada
emitida pelo xterm é descartada, inclusive respostas de posição do cursor e atributos
do dispositivo. Isso também suspende brevemente a digitação durante essa análise;
após ela, a entrada normal e as respostas a consultas novas passam. Não se usa um
temporizador para presumir que o replay acabou.

No navegador, queda, recusa da autenticação ou falha de protocolo deixam a
interface desconectada e rejeitam pedidos pendentes. Reabra a URL da execução
para conectar de novo.
Para voltar aos exemplos, limpe `ads.local-api` do armazenamento da aba e recarregue
sem fragmento. O cliente não registra token nem saída do terminal em logs.

Os comandos enviados e as mensagens recebidas são validados contra os Schemas.
O build gera validadores estáticos com o Ajv já presente nas dependências de
desenvolvimento, sem compilação dinâmica no navegador nem alteração de CSP.
Replay desde zero aceita o início do histórico ainda retido; depois disso,
uma lacuna na sequência encerra a conexão. Eventos repetidos são ignorados.

Na casca Tauri, o cliente envia comandos e recebe mensagens por IPC com o
processo Rust, que autentica no daemon. A credencial fica no Rust. Após uma
queda, a janela volta a conectar automaticamente e a casca verifica a prova
de identidade do daemon antes de enviar o token ou encaminhar comandos. Se
a prova estiver ausente ou incorreta, as tentativas param e a janela orienta
a reiniciar o núcleo pelo sinal `restart` do lançador, ou a parar e iniciar o
lançador. A janela também indica quando o limite de tentativas é atingido. Pedidos pendentes falham quando a conexão cai. O que for
digitado durante a queda é descartado e precisa ser digitado novamente
depois que o terminal voltar a aceitar entrada. O service worker fica
desativado nessa janela. O bundle é o mesmo da interface web.

## Partes sob demanda

O primeiro script traz só o que a tela conectada usa. Duas partes chegam depois, uma vez por carga
da página:

- os exemplos e o cliente falso (`src/sample/`), só quando a página abre sem conexão;
- o xterm.js e sua folha de estilo (`src/components/Terminal/engine.ts`), assim que há uma sessão na
  tela ou, sem sessão, quando o navegador fica livre depois da primeira tela, no mais tardar no prazo
  da propriedade `preloadTimeoutMs` do terminal (padrão 1000 ms). A moldura do terminal já está na
  tela, então nada muda de lugar quando ele chega.

Se uma parte não chega, um aviso traz o botão **Tentar de novo**. Se ela continua faltando e o
servidor já entrega outra versão desta interface, a página recarrega para trazer os nomes novos. Na
mesma versão, sem rede ou quando outra página responde (como a de entrada de um proxy, que não tem o
mesmo manifesto), o aviso fica. A tentativa termina quando outra sessão ou conexão é mostrada.

O build falha quando o primeiro script, com o que ele importa de saída, passa de 900 kB antes da
compressão. `UI_FIRST_SCRIPT_LIMIT_KB` troca o limite, em kB de 1000 bytes; vazio, zero, negativo ou
inválido, vale o padrão.

## Teste de fumaça do terminal no navegador

O teste `tests/web-terminal-browser.mjs` roda separadamente de `npm test`. No
CI, o job `browser-terminal` o executa no Linux, com o Chrome ou o Chromium do
runner, em todo push na `develop` e, em PRs, quando os filtros `ui` ou `pty` do
job `changes` do [workflow](../.github/workflows/ci.yml) casam: mudanças na
interface, no daemon, no host de terminais, no que eles usam ou no próprio
workflow. O job falha se não achar navegador.

O teste inicia o Vite na porta 5173, que precisa estar livre, e abre um
navegador sem janela. A interface se autentica no daemon por WebSocket e abre
um processo de teste no terminal xterm. Pelo Chrome DevTools Protocol (CDP), o
teste simula a digitação de atalhos, confere os bytes recebidos pelo processo
ao colar e verifica o texto copiado para a área de transferência do navegador.

Para rodar na sua máquina, compile os executáveis de debug na raiz do
repositório.

```sh
cargo build -p ads-ptyhost -p ads-daemon
```

O teste procura os dois em `target/debug`. Se usar `CARGO_TARGET_DIR`, mantenha
o mesmo valor ao compilar e ao executar o teste.

Defina `CHROMIUM_BIN` com o caminho do executável instalado. Por exemplo, para
Edge no PowerShell, use o caminho de instalação do Edge.

```powershell
$env:CHROMIUM_BIN = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe'
```

No Linux, ajuste o caminho para a instalação do Chromium.

```sh
export CHROMIUM_BIN=/usr/bin/chromium
```

Se o navegador não abrir o DevTools ou não responder com a página, o teste o
encerra e tenta de novo, até 3 vezes no total; se ele não abrir o DevTools na
última tentativa, a falha mostra o fim da saída de erro dele.
`BROWSER_LAUNCH_ATTEMPTS` troca o total por outro inteiro positivo; vazio ou
inválido, vale o padrão. Um processo de teste que não sai em 5 segundos é forçado;
se não sair em mais 5, o teste falha sem abrir outro navegador.

No mesmo terminal, entre em `ui/`, instale as dependências com Node.js 24 ou
superior e execute o teste.

```sh
cd ui
npm ci
npm run test:browser
```

Cada execução usa uma pasta própria `web-terminal-*` em `.test-tmp/`, na raiz do
repositório, para as configurações e a pasta de trabalho. O perfil do navegador é
um só, `.test-tmp/browser-profile`, reaproveitado entre execuções para que cada uma
não deixe um perfil novo no disco. Antes de usá-lo, o teste confere que é uma pasta
real, não um link nem uma junção, e apaga o `DevToolsActivePort` deixado antes. Se
não for uma pasta real, o teste para sem tocar no destino; mova o item para outro
lugar e rode de novo. Antes de repetir a abertura do navegador, o teste confere que
a pasta ainda é a mesma; se foi trocada, para sem apagar nada nela. O teste não
limita o tamanho do perfil em bytes: o cache pertence ao navegador e pode crescer
entre execuções. Para recomeçar, com nenhum teste rodando, mova a pasta para outro
lugar.

Só uma execução por vez usa o perfil. Enquanto roda, o teste mantém o arquivo
`.test-tmp/browser-profile.lock`, com o número do processo, e uma segunda execução
falha. Uma execução interrompida (Ctrl+C ou processo encerrado) deixa esse arquivo.
Confira que não há teste nem navegador de teste rodando, apague só o arquivo de
trava e rode de novo.

Depois de encerrar os processos, o teste remove os arquivos conhecidos e as pastas
vazias, inclusive quando falha. O conteúdo do perfil fica preservado. Se a limpeza
falhar, o aviso inclui o código do erro quando disponível e preserva o erro original
do teste. O teste não faz exclusão recursiva.

Se houver pastas `web-terminal-*` em `.test-tmp/` após a limpeza, o teste informa
a quantidade e o total de itens no primeiro nível delas, sem percorrer as
subpastas e ignorando links simbólicos. Pastas retidas podem conter um perfil
inteiro e só saem manualmente. Na raiz do repositório, liste-as com PowerShell.

```powershell
Get-ChildItem -LiteralPath .test-tmp -Directory -Filter 'web-terminal-*' |
  Where-Object { -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) }
```

No Linux ou macOS, liste com `find`.

```sh
find .test-tmp ! -path .test-tmp -prune -type d -name 'web-terminal-*' -print
```

No Linux e no macOS, o teste cria também uma pasta curta no diretório
temporário do sistema. Nela ficam o socket do host de terminais e o `TMPDIR` do
navegador: um socket Unix tem limite de tamanho no caminho, e no Linux o Chrome
aborta na partida quando o socket que ele cria abaixo do `TMPDIR` não cabe. O que
o navegador deixar ali também é preservado e informado.

Quando um processo falha ao partir, ou não fica pronto no prazo, a mensagem de
erro traz o final da saída de erro dele (até 20 linhas e 4000 caracteres), com
links e sequências longas como o token de acesso trocados por `[redacted]`. A
saída padrão, por onde o daemon entrega o link, não é incluída.

## Fila de tarefas e aprovações

Com a conexão autenticada, abra **Fila de tarefas**. O painel pede ao daemon o
ID da fila configurada (`queue.configured`), exibe o ID recebido e preenche o
campo **ID da fila** se ele estiver vazio. Clique em **Consultar** para ver o
estado e acessar as ações de criar, ligar ou parar a fila. A consulta mostra o
estado e os limites da última política registrada no histórico da fila, ou avisa
que a fila ainda não tem limites registrados. Com uma tarefa em execução, mostra
também o ID da sessão dela. Lista ainda as tarefas, com estado, pasta, ferramenta e
o motivo da falha, quando registrado: primeiro a que está em execução, depois as que
esperam e as demais, e avisa quando há mais do que as mostradas. A lista muda ao
consultar de novo.

Depois de consultar uma fila já criada, parada ou ligada, preencha **Texto da
tarefa** (até 120 caracteres), escolha **Pasta de trabalho** e **Ferramenta** e
clique em **Adicionar tarefa**. As opções vêm da lista que o núcleo informa, sem
os apelidos de pasta que a fila não aceita (com maiúsculas ou `:`, por exemplo).
Com a fila ligada, a tarefa pode começar em seguida. Se o pedido for recusado, o
texto continua preenchido.

Se a conexão cair antes da resposta, a tarefa pode já estar na fila. O painel
avisa e, depois de reconectar, traz os campos preenchidos: consulte a fila e
adicione de novo sem mudar nada. O pedido repete a mesma chave de idempotência, e
o núcleo não cria outra tarefa. Recarregar a página descarta essa chave.

Se a descoberta falhar, digite o `queue_id` de `local-identities.toml` em **ID da
fila** e clique em **Consultar**, ou feche e reabra o painel para tentar a
descoberta novamente. Se a consulta de descoberta ainda estiver em andamento
ao reabrir o painel, a nova tentativa só ocorre se a consulta falhar. Se o
daemon não oferecer a descoberta, o aviso orienta a atualizá-lo ou digitar o ID.
Se os controles da fila não tiverem iniciado, confira o diagnóstico do daemon
e reinicie-o. Consulte o [guia do daemon](../crates/daemon/README.md).

O aviso de descoberta é independente dos avisos de **Consultar**, **Criar
fila**, **Ligar fila** e **Parar fila**. Por exemplo, se a descoberta falhar
depois de uma consulta com um ID incorreto, os dois avisos continuam visíveis.
Quando o ID configurado é conhecido, o aviso de ID incorreto indica qual é
esse ID. Uma descoberta bem-sucedida limpa o aviso de descoberta.

Abra **Aprovações** para consultar as ações pendentes. Confira a lista registrada
de alvos, efeitos e caminhos na quarentena. Para aprovar, confira essa lista e
selecione **Confirmar aprovação**. Ações sem ensaio aprovável explicam a
restrição e podem ser negadas. Quando houver mais itens, consulte novamente
depois de responder aos itens exibidos. Se o daemon deixou de fora pedidos com
histórico ilegível, o painel mostra quantos são; o daemon escreve os ids na
saída de erro, e esses pedidos saem por `approval.close`. Os dois painéis usam
a mesma API local no navegador e na janela de desktop.

## Uso e contas

Abra **Uso e contas** abaixo do aviso “Em construção”. No modo de exemplo, o
painel mostra
perfis fictícios, o perfil da próxima sessão, a cota observada e restante por
janela, o saldo do orçamento da tarefa em USD e a sugestão de roteamento. Os
dados vêm dos exemplos de referência dos contratos. A sugestão é exibida para
consulta e o seletor fica desativado.

No modo conectado, o painel consulta `usage.get` a cada abertura e mostra as
contas configuradas em `[accounts]`, as janelas de cota e o gasto do mês quando o
adaptador de API está ligado. O daemon ainda não recebe observação de cota nem de
login: cada janela aparece como “Sem observação nesta janela.” e o painel não diz
se a conta está conectada. Valor positivo abaixo de um centavo aparece como
`<$0.01`, e o maior total que o contrato comporta, com `≥`. Enquanto a consulta
corre, se ela falha ou se o daemon não tem o comando, o painel avisa.

## Caixa de entrada

Acima de **Uso e contas**, o painel mostra as contagens da [caixa de entrada do dono](../docs/inbox.md#contagens-no-painel) por urgência e por idade. No modo conectado a interface envia `inbox.get` a cada conexão e a cada `VITE_INBOX_REFRESH_MS` milissegundos (padrão 60000, de 1000 a 2147483647). Sem contagem válida, ou com um daemon anterior ao comando, mostra indisponível. Em telas baixas a seção ocupa no máximo um terço da altura visível e rola por dentro.

## Grafo

O painel **Grafo** abre um `graph.json` escolhido neste aparelho, gravado pelo [`ads-graph-export`](../crates/adapters/workspace/README.md), confere o contrato e os índices das ligações e desenha o layout de forças em um canvas, sempre com o grafo inteiro à vista. O arquivo não é enviado a lugar nenhum; acima de 64 MB é recusado. Arrastar, aproximar, buscar e filtrar ainda não estão ligados à tela.

## Instalar a interface como aplicativo

Em `ui/`, execute `npm ci`, `npm run build` e `npm run preview` para
testar a instalação no PC. Abra o endereço local informado pelo Vite. Para servir
o aplicativo em outro endereço, publique `ui/dist/` em um servidor estático
HTTPS, incluindo o manifesto, os ícones e o service worker.

- No PC, abra a interface em um navegador compatível e use **Instalar
  aplicativo** na barra de endereço ou no menu do navegador.
- No Chrome e no Edge, o painel **Acesso remoto** também mostra o botão **Instalar
  aplicativo** enquanto o navegador oferece a instalação. O botão some depois de usado e
  volta quando o navegador faz uma nova oferta.
- No Android, abra o endereço HTTPS no Chrome e use a opção para instalar ou
  adicionar à tela inicial. No iPhone, abra no Safari e toque em
  **Compartilhar** e **Adicionar à Tela de Início**.

Sem rede, o aplicativo instalado abre um aviso de falta de conexão, no idioma do
aparelho, com um link para tentar de novo. Nenhuma tela é guardada para uso sem rede:
a abertura sempre vem do servidor.

Ao receber o aviso de atualização, recarregue a página. O aviso continua ao trocar de
conexão, e a versão nova só passa a valer quando uma página é aberta ou recarregada. Os arquivos da
versão anterior ficam guardados enquanto uma janela ainda pode pedi-los e saem quando a única janela
aberta já é da versão nova. O acesso remoto ao
núcleo ainda não existe: o painel **Acesso remoto** informa que o pareamento ainda não
está disponível e avisa quando o aparelho está sem rede. O cliente de um aparelho
pareado já nasce só leitura (`src/api/remoteReadOnly.ts`): só consultas seguem para o
núcleo e o resto é recusado antes do envio. Nenhuma tela o usa enquanto não há
transporte remoto. No celular, uma interface servida por HTTPS pode
ser instalada e aberta no modo de exemplo.

Na compilação da interface de desktop, ajuste estas variáveis de ambiente
para configurar as próximas tentativas.

- `VITE_DESKTOP_RETRY_INITIAL_MS` (250) e `VITE_DESKTOP_RETRY_MAX_MS` (5000)
  definem a espera inicial e máxima. A espera dobra a cada nova tentativa,
  inclusive após quedas sucessivas ou falhas de protocolo.
- `VITE_DESKTOP_RETRY_STABLE_MS` (10000) define por quanto tempo uma conexão
  deve ficar aberta para restaurar a espera inicial e o limite de tentativas.
- `VITE_DESKTOP_RETRY_MAX_ATTEMPTS` (12) limita as novas tentativas seguidas,
  contadas desde a primeira chamada (também quando a primeira abertura nunca
  conclui) e incluindo falhas genéricas durante a reconexão. Esgotado o limite,
  a janela para de tentar e mostra `retry_exhausted`.

Use inteiros positivos e limite os tempos a 2147483647 ms. Valores inválidos
usam o padrão e a espera inicial respeita o teto.
