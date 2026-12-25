# Prova da janela no Android e no iPhone

Responde a uma pergunta: a janela da casca, com a interface atual, abre nos dois sistemas de celular? É uma prova, não um produto. Nada é publicado nem assinado, e o aplicativo não se conecta a um computador: a interface abre com os dados de exemplo.

## Como roda

O [workflow](../.github/workflows/mobile-proof.yml) roda à mão ou em PR que muda `crates/shell/` ou o próprio workflow. Fica fora do `ci-ok` e não usa segredo.

| Sistema | Onde abre | Como o texto é lido |
|---|---|---|
| Android | Emulador acelerado em runner Linux, pacote de depuração só para `x86_64` | Árvore de acessibilidade (`uiautomator`) |
| iPhone | Simulador em runner macOS, compilação de depuração sem identidade de assinatura | Reconhecimento de texto na imagem da tela |

Cada job espera o texto `PROOF_TEXT` da interface, guarda uma imagem em retrato e uma em paisagem e confere que o processo continua o mesmo. Ele falha se o texto não aparecer em `PROOF_LIMIT_SECONDS` segundos ou se o aplicativo fechar sozinho. As imagens, o log e as medidas (`result.txt`) ficam 7 dias no artefato da execução. O Android guarda também imagens depois de tocar no menu, em **Uso e contas** e no terminal, que não decidem o resultado.

O emulador gira por `wm user-rotation`; o simulador, pelo menu **Device** do próprio Simulator, porque o `simctl` não gira o aparelho. O `result.txt` registra também a posição de cada texto e as áreas que o sistema cobre.

Os projetos nativos são gerados na execução (`tauri android init` e `tauri ios init`) em `crates/shell/gen/`, que o git ignora. A versão do Tauri CLI fica em `TAURI_CLI_VERSION` e acompanha a do `tauri` no `Cargo.lock`.

## O que a tela mostrou

Com a interface como está hoje, no Pixel 7 (Android 16) e no iPhone 17 (iOS 26.5):

| Assunto | Android | iPhone |
|---|---|---|
| Abre e desenha, nas duas orientações | Sim | Sim |
| Área segura em retrato | O cabeçalho fica atrás da barra de status, que cobre quase todo o botão **Menu** | O cabeçalho começa abaixo da barra |
| Área segura em paisagem | A barra de status cobre o título; a de navegação, o fim do terminal | O recorte da câmera cobre o começo das linhas: "Sample data" aparece como "ple data" |
| Menu | O toque em **Menu** não chega à interface; em **Uso e contas**, fora da barra, chega | Não testado: o `simctl` não toca na tela |
| Teclado | Não aparece: os dados de exemplo não têm campo de texto e o terminal é só leitura | Não testado |

Nos dois, a paisagem usa a disposição do desktop, com a lista ao lado do terminal, e a dica "Press Ctrl+Shift+X" não serve sem teclado físico. O estado da conexão aparece em retrato só como um ícone.

A interface não usa `viewport-fit=cover` nem `env(safe-area-inset-*)`; tratar a área segura é o primeiro passo antes de desenhar uma tela de celular.
