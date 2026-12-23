# Arquitetura

O Latch são três programas:

- **`latch.exe`** grava e fica na bandeja.
- **`latch-settings.exe`** só existe enquanto a janela está aberta. Conversa com o primeiro por um pipe local, acessível só ao usuário. Assim o gravador nunca carrega código de interface.
- **`latch-bench.exe`** só existe enquanto o teste do PC roda. A janela o abre e lê o resultado pela saída padrão. Um driver que trave durante o teste não derruba a gravação.

## O caminho de um quadro

1. **Captura.** A thread de vídeo espera o próximo instante de quadro e pega a imagem da Desktop Duplication. Com a tela parada ela dorme até algo mudar.
2. **Conversão.** O processador de vídeo da placa transforma BGRA em NV12 (ou P010), ajusta o tamanho (com barras pretas ou esticando, quando o formato da tela é outro) e mistura o cursor, tudo em uma operação. O quadro do Windows é devolvido logo em seguida. Segurá-lo até o quadro seguinte reduziu a captura pela metade com a GPU cheia.
3. **Codificação.** A textura vai para o codificador sem passar pela memória principal. Dois quadros ficam em voo.
4. **Buffer.** Os bytes codificados entram em um bloco de 1 MiB, junto com o áudio.
5. **Clipe.** Ao salvar, o Latch escreve um cabeçalho MP4 e copia os blocos atrás dele. Clipes longos são gravados um de cada vez, e os pedidos que chegam enquanto isso viram um só clipe, que termina no último.

## O buffer

O buffer é uma sequência de blocos de 1 MiB. O conteúdo deles já é o `mdat` de um MP4, então salvar é copiar, sem remontar pacotes. Um índice na memória guarda o tempo, o tamanho e a posição de cada pacote.

O lugar de um bloco é decidido quando ele fica cheio:

- **Memória:** nada vai para o disco até você salvar.
- **Disco:** cada bloco é escrito uma vez, com prioridade de E/S baixa. Se mais de 8 MB ficarem à espera, a prioridade volta ao normal até o disco alcançar.
- **Misto:** parte dos blocos fica na RAM durante toda a vida deles e nunca toca o SSD. O limite acompanha a memória livre do sistema. Quando um jogo ocupa a RAM, os blocos vão para o disco.

No disco há um único arquivo temporário, aberto sem o cache do Windows. Ele é apagado pelo próprio sistema quando o Latch fecha, mesmo em caso de falha. O espaço é reservado em passos de 256 MiB para o arquivo ficar em um pedaço só.

## Tempo e sincronia

Vídeo e áudio usam o mesmo relógio, o contador de desempenho do Windows. Cada pacote de som traz o instante em que foi capturado. Lacunas viram silêncio, e a diferença entre o relógio da placa de som e o do sistema é corrigida aos poucos.

Um quadro-chave sai a cada dois segundos **de relógio**. Contar quadros não serve, porque uma tela parada gera só dois por segundo e um clipe só pode começar em um quadro-chave.

## Áudio

Uma thread lê todas as fontes a cada 20 ms. A captura por processo do Windows permite duas coisas: gravar só a árvore de um programa, ou gravar tudo menos ela. É isso que evita o Discord duplicado na faixa do desktop.

O Windows filtra o processo escolhido e os filhos diretos dele. Nos testes, um processo neto escapou da exclusão. O Discord não é afetado, porque o som dele sai de um filho direto.

A faixa "Tudo" é a mistura das outras. Uma faixa em silêncio não passa pelo codificador.

## Placas de vídeo

Cada caminho até um codificador implementa o trait `Encoder` de `crates/encode/src/lib.rs`: entrega texturas, recebe quadros e devolve pacotes. Todos recebem a textura direto da GPU, sem cópia para a memória principal.

| Caminho | Arquivo | Placas |
|---|---|---|
| oneVPL | `vpl.rs` | Intel |
| NVENC | `nvenc.rs` | NVIDIA |
| Media Foundation | `mf.rs` | Qualquer uma cujo driver registre um codificador no Windows |

A função `backends` diz quais caminhos tentar em cada fabricante, do melhor para o pior, e `open` usa o primeiro que abrir. O fabricante vem primeiro porque segue as opções à risca. O do Windows fica como reserva, e a opção "Acesso à placa" permite escolhê-lo.

Ninguém garante quais opções um driver aceita, então cada caminho pergunta antes e desce uma escada de opções mais simples. Uma placa antiga usa o que tiver.

Quadros-chave, tempos de decodificação e cabeçalhos são iguais para todos e ficam em `packager.rs`. Um caminho novo precisa de um `Encoder` e de um lugar em `backends`.

## O teste do PC

O `latch-bench` passa cada codec por cada caminho em três situações, com quadros em movimento e granulado que pesam como os de um jogo:

1. O mais rápido possível, para saber a folga.
2. No ritmo da gravação, para contar o tempo de CPU por quadro.
3. Ao lado de um jogo sintético que ocupa a GPU inteira, com e sem a gravação em trechos alternados. É daqui que sai a perda de desempenho.

Vence o melhor codec que tenha o dobro da velocidade necessária, não atrase ao lado do jogo e não pese mais que o codec mais leve, fora a margem de erro. Se nenhum servir, a taxa de quadros desce um degrau. O teste também mede o disco e a memória e escolhe onde guardar o replay. Duração, qualidade, monitor, som e atalhos são gosto seu e não mudam.

## A janela

As páginas ficam em `pages.rs`, com o áudio e o teste em arquivos próprios. Os controles são desenhados em `widgets.rs`, as cores e fontes ficam em `theme.rs` e o movimento em `motion.rs`.

O que não interrompe a gravação vale na hora, como atalhos, volumes e nomes de faixas. O resto espera o botão **Aplicar**, porque recomeçar a gravação apaga o replay guardado. `Config::restarts_recording` decide a diferença.
