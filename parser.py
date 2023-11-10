import xmltodict
import requests

r = requests.get("https://nyaa.si/?page=rss&c=1_2&f=0&q=link%20click")
d = xmltodict.parse(r.text)
print(d)
d = d['rss']['channel']
print(d['item'][0]['title'])
