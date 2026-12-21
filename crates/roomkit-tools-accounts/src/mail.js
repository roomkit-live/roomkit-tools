function run(argv) {
    const mail = Application("com.apple.mail");
    if (!mail.accounts.length) return JSON.stringify({error: "accounts"});
    const messages = mail.inbox.messages;
    const count = messages.length;
    if (argv[0] === "test") return JSON.stringify({ok: true});
    if (argv[0] === "list") {
        const rows = [];
        for (let i = 0; i < Math.min(count, Number(argv[1])); ++i) {
            const m = messages[i];
            const id = String(m.id());
            const row = {
                id: id, sender: String(m.sender() || "").slice(0, 320),
                subject: String(m.subject() || "").slice(0, 512),
                received: m.dateReceived().toISOString(), read: m.readStatus()
            };
            if (String(m.id()) === id) rows.push(row);
        }
        return JSON.stringify({result: rows, more_available: count > rows.length});
    }
    if (argv[0] === "get") {
        const m = messages.byId(Number(argv[1]));
        if (String(m.id()) !== argv[1]) return JSON.stringify({error: "missing"});
        const body = String(m.content() || "");
        return JSON.stringify({result: {
            id: argv[1], body: body.slice(0, 12000), truncated: body.length > 12000
        }});
    }
}
