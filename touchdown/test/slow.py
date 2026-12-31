"""A line to Virtax on which every answer takes longer, so that something else can happen before it is heard.
slow.py TO SECONDS   Listens on this machine's own address, at the port that Virtax has too."""
import asyncio
import sys

to, seconds, PORT = sys.argv[1], float(sys.argv[2]), 7400


async def pass_on(reader, writer, wait):
    """In the order in which it came, each piece this long after it came."""
    pieces, clock = asyncio.Queue(), asyncio.get_running_loop().time

    async def write():
        while (piece := await pieces.get())[1]:
            await asyncio.sleep(max(0, piece[0] - clock()))
            writer.write(piece[1])
            await writer.drain()
        writer.close()

    writing = asyncio.create_task(write())
    try:
        while data := await reader.read(1 << 16):
            pieces.put_nowait((clock() + wait, data))
    except OSError:
        pass
    pieces.put_nowait((0, b""))
    await asyncio.gather(writing, return_exceptions=True)


async def serve(reader, writer):
    far = await asyncio.open_connection(to, PORT)
    await asyncio.gather(pass_on(reader, far[1], 0), pass_on(far[0], writer, seconds))


async def main():
    async with await asyncio.start_server(serve, "127.0.0.1", PORT) as server:
        await server.serve_forever()


asyncio.run(main())
