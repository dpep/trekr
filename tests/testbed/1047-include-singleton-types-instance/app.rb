class Page
  def initialize
    @tags = Tags.instance
  end

  def show
    Tags.instance.uri_for(1)
    tags = Tags.instance
    tags.uri_for(2)
    @tags.uri_for(3)
    SubTags.instance.extra
    Shop::Till.instance
  end
end
