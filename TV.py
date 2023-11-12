import requests


class Show:
    def __init__(self, ID):
        query = query
        data = None
        search_by_query()
        if data:  # only if there were search results
            data = data[0]  # take first search result
            ID = data["mal_id"]  # set an ID

            title = None
            for title in data["titles"]:  # check through each title to find an english one
                if title["type"] == "English":
                    title = title["title"]
            if title is None:  # If no english one was found, use the default one
                title = data["titles"][0]["title"]

            episodesAmt = data["episodes"]
            animeType = data["type"]
            description = data["synopsis"]
            episodes = get_episodes_by_id()
        else:
            print("show not found")

    def search_by_query(self):
        r = requests.get(f"https://api.jikan.moe/v4/anime?q={query}")
        data = r.json()["data"]

    def get_episodes_by_id(self):
        r = requests.get(f"https://api.jikan.moe/v4/anime/{ID}/episodes")
        data = r.json()["data"]
        episodes = []
        if data:
            for episode in data:
                filler = False
                if episode["filler"] or episode["recap"]:
                    filler = True
                episodes.append({
                    "#": episode["mal_id"],
                    "title": episode["title"],
                    "filler": filler
                })
            return episodes
        else:
            print("no eps found")
            return []


class search_by_query:
    def __init__(self, query, epnum, file):
        r = requests.get(f"https://api.jikan.moe/v4/anime?q={query}")
        data = r.json()["data"]
        self.found = False
        if data:  # only if there were search results
            self.found = True
            data = data[0]  # take first search result
            self.ID = data["mal_id"]  # set an ID

            self.title = None
            for title in data["titles"]:  # check through each title to find an english one
                if title["type"] == "English":
                    self.title = title["title"]
            if title is None:  # If no english one was found, use the default one
                self.title = data["titles"][0]["title"]

            self.episodesAmt = data["episodes"]
            if self.episodesAmt is None:
                self.episodesAmt = 0
            self.animeType = data["type"]
            self.description = data["synopsis"]
            self.episodes = [None] * self.episodesAmt
            try:
                self.episodes[epnum - 1] = file
            except Exception:
                for i in range(epnum - len(self.episodes)):
                    self.episodes.append(None)
                self.episodes[epnum - 1] = file
        else:
            self.title = query
            self.episodes = [] * epnum
            self.episodes[epnum - 1] = file
