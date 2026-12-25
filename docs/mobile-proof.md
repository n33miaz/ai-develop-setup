# Prova da janela no Android e no iPhone

Responde a uma pergunta: a janela da casca, com a interface atual, abre nos dois sistemas de celular? É uma prova, não um produto. Nada é publicado nem assinado, e o aplicativo não se conecta a um computador: a interface abre com os dados de exemplo.

## Como roda

O [workflow](../.github/workflows/mobile-proof.yml) roda à mão ou em PR que muda `crates/shell/` ou o próprio workflow. Fica fora do `ci-ok` e não usa segredo.

| Sistema | Onde abre | Como o texto é lido |
|---|---|---|
| Android | Emulador acelerado em runner Linux, pacote de depuração só para `x86_64` | Árvore de acessibilidade (`uiautomator`) |
| iPhone | Simulador em runner macOS, compilação de depuração sem identidade de assinatura | Reconhecimento de texto na imagem da tela |

Cada job espera o texto `PROOF_TEXT` da interface, guarda uma imagem em retrato e uma em paisagem e confere que o processo continua o mesmo. Ele falha se o texto não aparecer em `PROOF_LIMIT_SECONDS` segundos ou se o aplicativo fechar sozinho. As imagens, o log e as medidas (`result.txt`) ficam 7 dias no artefato da execução. O Android guarda também uma imagem do menu e uma do toque no terminal, que não decidem o resultado.

O `simctl` não gira o aparelho. Para a paisagem no iPhone, o job instala uma cópia da mesma compilação cujo `Info.plist` só permite essa orientação.

Os projetos nativos são gerados na execução (`tauri android init` e `tauri ios init`) em `crates/shell/gen/`, que o git ignora. A versão do Tauri CLI fica em `TAURI_CLI_VERSION` e acompanha a do `tauri` no `Cargo.lock`.
