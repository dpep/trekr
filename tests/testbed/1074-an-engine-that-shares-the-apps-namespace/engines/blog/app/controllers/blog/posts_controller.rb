module Blog
  class PostsController < ActionController::Base
    def index
      home_path
      posts_path
      main_app.home_path
    end
  end
end
