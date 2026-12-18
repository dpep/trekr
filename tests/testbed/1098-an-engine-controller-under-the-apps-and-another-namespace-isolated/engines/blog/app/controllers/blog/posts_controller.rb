module Blog
  class ApplicationController < ::ApplicationController
  end
  class PostsController < ApplicationController
    def index
      home_path
      posts_path
    end
  end
end
