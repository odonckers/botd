"""Call exercise_memory(client) after operator hello in the isolated Wire fixture."""


def exercise_memory(client):
    key = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"

    def check(code, **fields):
        client.request(500, "curate_memory", **fields)
        frame = client.read()
        assert frame["type"] == "error" and frame.get("id") == 500, frame
        assert frame["code"] == code and "synthetic" not in frame["message"], frame

    for call in [
        dict(call="capabilities"),
        dict(call="list", kinds=["fact"], pinned=True, text="synthetic", limit=500, cursor=None),
        dict(call="export"),
        dict(call="edit", id=key, change=dict(content="synthetic", subject_ids=[key], valid_to=None)),
        dict(call="import", files=[dict(path="synthetic.md", content="synthetic")]),
        *(dict(call=name, id=key) for name in ("read", "pin", "unpin", "forget")),
    ]:
        check("memory_unavailable", bot="scout", call=call)
    check("memory_unavailable", bot="scout", mind="person", call=dict(call="list"))
    check("memory_unavailable", bot="a" * 64, mind="bot", call=dict(call="edit", id=key, change={}))
    check("malformed", call=dict(call="list"))
    check("malformed", bot="scout")
    for bot in ("", "person", "Scout", "a" * 65, "a/b"):
        check("malformed", bot=bot, call=dict(call="list"))
    check("malformed", bot="scout", mind="other", call=dict(call="list"))
    for call in [
        dict(call="list", kinds={}), dict(call="import", files=None),
        dict(call="edit", id=key, change=dict(subject_ids=False)),
        {}, dict(call="create"), dict(call="list", pinned=1), dict(call="list", kinds=[1]),
        dict(call="list", limit=65536), dict(call="list", text=False), dict(call="pin"),
        dict(call="read", id="synthetic"), dict(call="edit", id=key, change=[]),
        dict(call="edit", id=key, change=dict(subject_ids=["bad"])),
        dict(call="import", files=[dict(content="synthetic")]),
    ]:
        check("malformed", bot="scout", mind="bot", call=call)
    client.request(501, "describe_server")
    assert client.result(501)["kind"] == "server"
