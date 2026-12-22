# Arquitetura

O Latch são dois programas. O `latch.exe` grava e fica na bandeja. O `latch-settings.exe` só existe enquanto a janela está aberta e conversa com o primeiro por um pipe local, acessível só ao usuário. Assim o gravador nunca carrega código de interface.

## O caminho de um quadro

1. **Captura.** A thread de vídeo espera o próximo instante de quadro e pega a imagem da Desktop Duplication. Com a tela parada ela dorme até algo mudar.
2. **Conversão.** O processador de vídeo da placa transforma BGRA em NV12 (ou P010), ajusta o tamanho e mistura o cursor, tudo em uma operação. O quadro do Windows é devolvido logo em seguida. Segurá-lo até o quadro seguinte reduziu a captura pela metade com a GPU cheia.
3. **Codificação.** A textura vai para o codificador sem passar pela memória principal. Dois quadros ficam em voo.
4. **Buffer.** Os bytes codificados entram em um bloco de 1 MiB, junto com o áudio.
5. **Clipe.** Ao salvar, o Latch escreve um cabeçalho MP4 e copia os blocos atrás dele.

## O buffer

O buffer é uma sequência de blocos de 1 MiB. O conteúdo deles já é o `mdat` de um MP4, então salvar é copiar, sem remontar pacotes. Um índice na memória guarda o tempo, o tamanho e a posição de cada pacote.

O lugar de um bloco é decidido quando ele fica cheio:

- **Memória:** nada vai para o disco até você salvar.
- **Disco:** cada bloco é escrito uma vez, com prioridade de E/S baixa.
- **Misto:** parte dos blocos fica na RAM durante toda a vida deles e nunca toca o SSD. O limite acompanha a memória livre do sistema. Quando um jogo ocupa a RAM, os blocos vão para o disco.

No disco há um único arquivo temporário, aberto sem o cache do Windows. Ele é apagado pelo próprio sistema quando o Latch fecha, mesmo em caso de falha. O espaço é reservado em passos de 256 MiB para o arquivo ficar em um pedaço só.

## Tempo e sincronia

Vídeo e áudio usam o mesmo relógio, o contador de desempenho do Windows. Cada pacote de som traz o instante em que foi capturado. Lacunas viram silêncio, e a diferença entre o relógio da placa de som e o do sistema é corrigida aos poucos.

Um quadro-chave sai a cada dois segundos **de relógio**. Contar quadros não serve, porque uma tela parada gera só dois por segundo e um clipe só pode começar em um quadro-chave.

## Áudio

Uma thread lê todas as fontes a cada 20 ms. A captura por processo do Windows permite duas coisas: gravar só a árvore de um programa, ou gravar tudo menos ela. É isso que evita o Discord duplicado na faixa do desktop.

O Windows filtra o processo escolhido e os filhos diretos dele. Nos testes, um processo neto escapou da exclusão. O Discord não é afetado, porque o som dele sai de um filho direto.

A faixa "Tudo" é a mistura das outras. Uma faixa em silêncio não passa pelo codificador.

## Outra placa de vídeo

Um codificador novo implementa o trait `Encoder` de `crates/encode/src/lib.rs`: entrega texturas, recebe quadros e devolve pacotes. A função `open` escolhe a implementação pelo fabricante da GPU. O resto do programa não muda.

O codificador da Intel pede ao driver o melhor conjunto de ferramentas e desce uma escada de opções mais simples se ele recusar. Uma placa mais antiga usa o que tiver.
