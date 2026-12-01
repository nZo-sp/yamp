Scope simple and lightweight audio player (modular)
# Player module
- write it in rust, we must keep impact on system low
- run as demon, any gui or tui can attach to it via websocket and gets realtime data and control the demon
- controllable by agents so it needs to expose a simple http on localhost, no protection, it serves an index with commands available, use the starndard that an agents will read. It expose http endpoints to control the demon
- the demon as a queue of playing song, it starts empty everytime
- the demon has access to a library folder, the user can change this in settings
- for each song in the library the demon stores a sqlite with information about the songs that can enrish the song via commands by an human via tui or by agents via http. This info are: tags, lyrics
- if the queue is empty and the user/agent press "play" it set the entire library as queue shuffled
- if the queue is empty and the user/agent press "play <tag1,tag2,...>" it set the library mathing that tags as queue shuffled
- the user/agent can chose to toggle on or off loop of queue
- the user/agent can enqueue a song or songs matching tags after the current playing song, at the end of the queue or just now
- the user/agent can skip to next skip to prev pause stop clear queue skip a song at a specific time set output volume

# Provider module (multiple provider supported)
- write it in rust, we must keep impact on system low
- run as demon, any gui or tui can attach to it via websocket and gets realtime data and control the demon (it should share the same http/IPC handler of the player module)
- Each provider can let the user to: search songs, download them in the library folder
- First provider developed uses yt-dl

# TUI module
- write it in rust, we must keep impact on system low
- It can attach to the demon in order to let the user to search song, download them, enqueue them from library and so on, play pause volume, all controls

# Expansion (not in plan for the current work)
- architecture needs to take in account that in future we can add expansions like, sound effect and tuining, so we should think to a some kind of sound pipeline where we can attach "nodes" affecting the sound and pass to the next node, the last node is the output