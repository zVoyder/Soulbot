# Discord Local Voice

Progetto privato, separato da Dot Bridge: un assistente vocale Discord self-hosted per Windows. Il PC esegue trascrizione, modelli e sintesi. La connessione vocale passa comunque da Discord; non è un'app di chiamate offline. Non usa Dot, né la sintesi predefinita di Windows.

## Stato

Questo primo commit implementa e testa il coordinatore conversazionale in TypeScript. **Non è ancora un bot che si connette a Discord, né un installer Windows.** L'integrazione DAVE, la ricezione reale, il tray e i download sono passaggi successivi. Niente token nel repository.

```sh
npm test
```

Usare Node 24 o superiore. I test coprono riconoscimento del destinatario, precedenza fra richieste, cancellazione e ripresa, risultati asincroni tardivi, sovrapposizione fra interlocutori e cambio personaggio.

[Vedi architettura e prove di accettazione](docs/architecture.md).
