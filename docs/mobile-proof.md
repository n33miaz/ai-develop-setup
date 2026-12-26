# Prova da janela no Android e no iPhone

Responde a uma pergunta: a janela da casca, com a interface atual, abre nos dois sistemas de celular? É uma prova, não um produto. Nada é publicado nem assinado, e o aplicativo não se conecta a um computador: a interface abre com os dados de exemplo.

## Como roda

O [workflow](../.github/workflows/mobile-proof.yml) roda à mão ou em PR que muda `crates/shell/` ou o próprio workflow. Fica fora do `ci-ok` e não usa segredo.

| Sistema | Onde abre | Como o texto é lido |
|---|---|---|
| Android | Emulador acelerado em runner Linux, pacote de depuração só para `x86_64` | Árvore de acessibilidade (`uiautomator`) |
| iPhone | Simulador em runner macOS, compilação de depuração sem identidade de assinatura | Reconhecimento de texto na imagem da tela |

Cada job espera o texto `PROOF_TEXT` da interface, guarda uma imagem em retrato e uma em paisagem e confere que o processo continua o mesmo. Ele falha se o texto não aparecer em `PROOF_LIMIT_SECONDS` segundos ou se o aplicativo fechar sozinho. O do Android falha também se uma barra do sistema ou o recorte da câmera cobrir um texto da interface, em qualquer das orientações (`check-bars.py`). As imagens, o log e as medidas (`result.txt`) ficam 7 dias no artefato da execução. O Android guarda também imagens depois de tocar no menu, em **Uso e contas** e no terminal, que não decidem o resultado.

O emulador gira por `wm user-rotation`; o simulador, pelo menu **Device** do próprio Simulator, porque o `simctl` não gira o aparelho. O `result.txt` registra também a posição de cada texto e as áreas que o sistema cobre.

Os projetos nativos são gerados na execução (`tauri android init` e `tauri ios init`) em `crates/shell/gen/`, que o git ignora. No Android, o passo seguinte aplica `crates/shell/android/system-bars.patch` à `MainActivity` gerada e falha se ela não for a esperada. A versão do Tauri CLI fica em `TAURI_CLI_VERSION` e acompanha a do `tauri` no `Cargo.lock` (os dois primeiros números). O teste `tools/test_mobile_proof.py`, que roda em todo PR, confere essa versão e se o `PROOF_TEXT` ainda está na interface: a prova não roda quando só eles mudam na origem.

## O que a tela mostrou

Com a interface como está hoje, no Pixel 7 (Android 16) e no iPhone 17 (iOS 26.5):

| Assunto | Android | iPhone |
|---|---|---|
| Abre e desenha, nas duas orientações | Sim | Sim |
| Área segura em retrato | O cabeçalho começa abaixo da barra de status, e o terminal termina acima da de navegação | O cabeçalho começa abaixo da barra |
| Área segura em paisagem | Nada fica sob as barras nem sob o recorte da câmera (`displayCutout frame=[0,0][136,1080]`): o título começa em x=178 e y=116, abaixo da barra de status (74), e o terminal termina em y=977, acima da de navegação (1017) | O recorte da câmera não cobre mais o começo das linhas: "Sample data" aparece inteiro, em x=232. O cabeçalho ainda guarda no alto a distância do retrato |
| Menu | O toque em **Menu** e em **Uso e contas** chega à interface | Não testado: o `simctl` não toca na tela |
| Teclado | Não aparece: os dados de exemplo não têm campo de texto e o terminal é só leitura | Não testado |

Nos dois, a paisagem usa a disposição do desktop, com a lista ao lado do terminal, e a dica "Press Ctrl+Shift+X" não serve sem teclado físico. O estado da conexão aparece em retrato só como um ícone.

A interface usa `viewport-fit=cover` e `env(safe-area-inset-*)`. Dois limites vêm do que o sistema informa à página:

- **iPhone:** depois de girar, a página ainda recebe as distâncias do retrato, com os lados em 0. Numa janela larga e baixa, `ui/src/styles/global.css` usa a distância do alto também nos lados quando os dois vêm em 0.
- **Android:** o WebView do emulador (133) informa o recorte da câmera, mas informa 0 para as barras de status e de navegação na paisagem; os mais novos informam tudo. Para não depender da versão, a janela nativa deixa a página fora das barras, do recorte e do teclado e informa 0 para os três. As faixas das barras mostram o fundo da janela, claro ou escuro como o sistema, e não o tema escolhido na interface.

Num celular deitado (janela larga e baixa, com toque) a altura mínima do terminal é de 5rem, e o número de linhas segue o que sobra: 6 linhas no emulador, sem rolar a página. Quando os avisos e painéis acima ocupam quase toda a janela, como na página conectada a um computador, ficam 4 linhas e a página rola.

## Medidas

Medidas em 25/12/2026, em runners do GitHub, com o pacote de depuração. O tempo até desenhar é um intervalo: a última conferência sem o texto e a primeira com ele.

| Medida | Android | iPhone |
|---|---|---|
| Job sem cache | 5 min 48 s | 9 min 33 s |
| Pacote | 32,8 MB (APK) | 56,7 MB (pasta), 14,4 MB em zip |
| Do início à interface desenhada | 3,6 a 7,8 s na execução mais rápida; 3,9 a 11,8 s em outra | 2,8 a 16,7 s na mais rápida; 77 a 102 s na mais lenta |

O tempo do iPhone varia com a carga do runner logo depois de ligar o simulador e não prevê o de um aparelho.
