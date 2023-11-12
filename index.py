import os
import anitopy
import TV
from time import sleep

series = []
homepath = "E:/MEDIA/TV/"
synonyms = {'/Jujutsu Kaisen': 40748, '/[] Jujutsu KaisenS2': 40748, '/JUJUTSU KAISEN Season.2': 51009, 'Guilty Crown + OVA': 10793, 'Heavenly Delusion': 53393, 'Tokyo Ghoul Re/[DB]Tokyo Ghoul Re': 36511, 'Tokyo Ghoul Re/Extras/[DB]Tokyo Ghoul Re - NCEDv1': 36511, 'Tokyo Ghoul Re/Extras/[DB]Tokyo Ghoul Re - NCEDv2': 36511, 'Tokyo Ghoul Re/Extras/[DB]Tokyo Ghoul Re - NCOP': 36511, 'Tokyo Ghoul Re': 36511, 'Link Click': 44074, 'Zom100 season 1/[SubsPlease] Zom 100 - Zombie ni Naru made ni Shitai 100 no Koto': 54112, 'Jujutsu Kaisen': 40748, 'Sword Art Online II': 21881, 'Sword Art Online': 11757, 'Sword Art Online Alternative Gun Gale Online - 01 ~ 12': 36475, 'Sword Art Online Alternative Gun Gale Online': 36475, 'Sword Art Online Alternative - Gun Gale Online': 36475, 'Sword Art Online Alternative - Gun Gale Online - 01 ~ 12': 36475, 'Hunter x Hunter': 136, 'frieren/[SubsPlease] Sousou no Frieren': 52991, 'frieren/[SubsPlease] Sousou no Frieren - 02': 2398, 'PLUTO': 35737, 'attack on titan lost girls/[BlurayDesuYo] Shingeki no Kyojin - Lost Girls OVA': 36106, 'attack on titan lost girls/[BlurayDesuYo] Shingeki no Kyoujin - Lost Girls OVA': 36106, 'Tokyo Ghoul': 22319, 'Yuukoku no Moriarty Moriarty the Patriot/Yuukoku no Moriarty/[DB]Yuukoku no Moriarty': 40911, 'Tensei Shitara Slime Datta Ken Coleus no Yume/[SubsPlease] Tensei shitara Slime Datta Ken - Coleus no Yume': 54565, 'Kusuriya no Hitorigoto/[SubsPlease] Kusuriya no Hitorigoto': 54492, 'Shingeki no Kyojin - The Final Season Part 3/[SubsPlease] Shingeki no Kyojin - The Final Season Part 3': 51535, 'attack on titan season 1/Attack on Titan/Season 1/Attack on Titan - 01 - To You, in 2000 Years The Fall of Shiganshina, Part 1': 40028, 'Undead Unluck/Undead Unluck': 52741, 'Star Wars Visions S01/Star Wars Visions': 49357, 'Shiguang Dailiren II/[SubsPlease] Link Click': 49413, 'Fruits Basket 1st Season/[SubsPlease] Fruits Basket': 38680, 'Fruits Basket (2019-2022) (Season 1+2+3+Movie)/Fruits Basket Prelude': 40417, 'Fruits Basket (2019-2022) (Season 1+2+3+Movie)/Fruits Basket': 40417, 'Fruits Basket': 120, 'Kono Subarashii Sekai ni Shukufuku wo! (KonoSuba)': 30831}
library = {}
done = 0

for r, d, f in os.walk(homepath):
    # folder = r.replace("\\", "/").split("/")
    # if folder not in series:
    #     series.append(folder)
    for file in f:
        if file.split(".")[-1] in ["mkv", "mp4"]:
            filename = (r.replace("\\", "/") + "/" + file).replace(homepath, "").replace("New-raws", "")
            fullfile = r.replace("\\", "/") + "/" + file
            print(filename)
            anime = anitopy.parse(filename)
            if "anime_title" in anime:
                if "episode_number" in anime:
                    try:
                        anime["episode_number"] = float(anime["episode_number"])
                        anime["episode_number"] = int(anime["episode_number"])
                    except Exception:
                        anime["episode_number"] = 0
                else:
                    anime["episode_number"] = 0
                print(anime["anime_title"], "-", anime["episode_number"])
                synonym = anime["anime_title"]
                epnum = anime["episode_number"]
                if synonym in synonyms:
                    anime = library[synonyms[synonym]]
                    try:
                        anime.episodes[epnum - 1] = fullfile
                    except Exception:
                        for i in range(epnum - len(anime.episodes)):
                            anime.episodes.append(None)
                        anime.episodes[epnum - 1] = file
                else:
                    anime = TV.search_by_query(anime["anime_title"], anime["episode_number"], fullfile)
                    sleep(1)
                if anime.found:
                    print(f"{anime.title} - {epnum}")
                    print(f"{anime.title} has {anime.episodesAmt} eps")
                    synonyms[synonym] = anime.ID
                else:
                    print(f"ERROR !!! {anime.title}")
                library[anime.ID] = anime


for anime in library:
    anime = library[anime]
    for ep in anime.episodes:
        if ep is not None:
            print(anime.title, "-", str(anime.episodes.index(ep) + 1))

print(synonyms)
