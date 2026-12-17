class TopicQuery
  def list_latest
  end
end

class Helper
  def tidy
  end
end

module Plugin
  def self.on_enabled
    yield
  end
end

module VotingExtension
  def list_votes
  end

  def list_unvoted
  end
end

Plugin.on_enabled { TopicQuery.prepend(VotingExtension) }

class ListController
  def votes
    TopicQuery.new.list_votes
  end

  def tidy_up
    TopicQuery.new.tidy
  end
end
