import requests


class Show:
    def __init__(self, query):
        self.query = query
        self.data = None
        self.search_by_query()
        if self.data:  # only if there were search results
            self.data = self.data[0]  # take first search result
            self.ID = self.data["mal_id"]  # set an ID

            self.title = None
            for title in self.data["titles"]:  # check through each title to find an english one
                if title["type"] == "English":
                    self.title = title["title"]
            if self.title is None:  # If no english one was found, use the default one
                self.title = self.data["titles"][0]["title"]

            self.episodesAmt = self.data["episodes"]
            self.animeType = self.data["type"]
            self.description = self.data["synopsis"]
            self.episodes = self.get_episodes_by_id()
        else:
            print("show not found")

    def search_by_query(self):
        r = requests.get(f"https://api.jikan.moe/v4/anime?q={self.query}")
        self.data = r.json()["data"]

    def get_episodes_by_id(self):
        r = requests.get(f"https://api.jikan.moe/v4/anime/{self.ID}/episodes")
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
